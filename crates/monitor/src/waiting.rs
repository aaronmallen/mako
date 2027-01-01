//! What a setup still needs on this computer.

use std::sync::Mutex;

use mako_config::{File, Settings, SourceType, setup::Waiting};
use mako_model::{Destination, Edit, Instruction, ItemEdit, ItemId, Rule, ShownSetup};

use crate::{Change, ChangeNews, Error, Monitor, WatcherState, changes::lock, monitor::commit};

impl Monitor {
  pub fn complete_destination(&self, id: ItemId, value: Destination) -> Change {
    self.change_watcher(Instruction::Edit(Edit::Destination(ItemEdit::Replace {
      id,
      value,
      version: 0,
    })))
  }

  /// A retry picks up at the first rule that still names the destination.
  pub async fn omit(&self, what: Omit) -> Result<(), OmitError> {
    if let Omit::Destination(id) = what {
      let watcher = self.watcher();
      let Some(shown) = watcher
        .shown()
        .as_ref()
        .filter(|shown| !shown.is_old && *watcher.state() == WatcherState::Watching)
      else {
        return Err(OmitError::Watcher(ChangeNews::NotSent(watcher.state().clone())));
      };
      if !self
        .settings()
        .waiting()
        .destinations
        .iter()
        .any(|item| item.id() == id)
      {
        return Ok(());
      }
      for item in &shown.watching.setup.rules {
        let rule = item.value();
        if !rule.destinations().contains(&id) {
          continue;
        }
        let targets = rule
          .destinations()
          .iter()
          .copied()
          .filter(|target| *target != id)
          .collect();
        let value = Rule::new(
          rule.name(),
          rule.condition(),
          rule.hosts().clone(),
          targets,
          rule.starter(),
        );
        let edit = Edit::Rule(ItemEdit::Replace {
          id: item.id(),
          value,
          version: item.version(),
        });
        let mut change = self.change_watcher(Instruction::Edit(edit));
        let answer = change.next().await.unwrap_or(ChangeNews::CannotTell);
        if !matches!(answer, ChangeNews::Saved(_) | ChangeNews::SavedNotShown(_)) {
          return Err(OmitError::Watcher(answer));
        }
      }
    }
    self
      .update_settings(|settings| {
        let mut waiting = settings.waiting().clone();
        match what {
          Omit::Approval(id) => waiting.approvals.retain(|item| *item != id),
          Omit::Destination(id) => waiting.destinations.retain(|item| item.id() != id),
          Omit::Outside => waiting.outside = false,
        }
        settings.with_waiting(waiting)
      })
      .map_err(OmitError::Settings)?;
    Ok(())
  }

  pub fn waiting(&self) -> Result<Needed, Error> {
    let watcher = self.watcher();
    let current = watcher
      .shown()
      .as_ref()
      .filter(|shown| !shown.is_old && *watcher.state() == WatcherState::Watching);
    if let Some(shown) = current {
      finished(&self.file, &self.settings, &shown.watching.setup)?;
    }
    let settings = self.settings();
    let mut waiting = settings.waiting().clone();
    let has = |id: &ItemId, source| {
      settings
        .hosts()
        .iter()
        .any(|host| host.id() == *id && host.source() == source)
    };
    waiting.keys.retain(|id| has(id, SourceType::TrueNas));
    waiting.approvals.retain(|id| has(id, SourceType::Agent));
    Ok(Needed {
      current: current.is_some(),
      waiting,
    })
  }
}

pub struct Needed {
  /// Only a current watcher can say which destinations and outside address still wait.
  pub current: bool,
  pub waiting: Waiting,
}

#[derive(Clone, Copy, Debug)]
pub enum Omit {
  Approval(ItemId),
  Destination(ItemId),
  Outside,
}

#[derive(Debug)]
pub enum OmitError {
  Settings(Error),
  Watcher(ChangeNews),
}

/// Save before showing the report, so a removal after a restart cannot bring the line back.
pub(crate) fn finished(file: &File, settings: &Mutex<Settings>, setup: &ShownSetup) -> Result<(), mako_config::Error> {
  let done = |id| setup.destinations.iter().any(|item| item.id() == id);
  {
    let settings = lock(settings);
    let waiting = settings.waiting();
    if !(waiting.outside && setup.outside.is_some() || waiting.destinations.iter().any(|item| done(item.id()))) {
      return Ok(());
    }
  }
  commit(file, settings, |settings| {
    let mut waiting = settings.waiting().clone();
    waiting.outside &= setup.outside.is_none();
    waiting.destinations.retain(|item| !done(item.id()));
    Ok(settings.with_waiting(waiting))
  })?;
  Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
  use std::sync::{Arc, atomic::Ordering};

  use mako_config::{Host, Keyring, setup};
  use mako_model::{Condition, EditRefusal, Item, RuleHosts, Secret, Service};
  use mako_updater::Updater;
  use mako_watcher::{Now, Replacement, Running, StateFile, Storage};

  use super::*;
  use crate::{
    daemon::way::Way,
    monitor::tests::monitor::{StandIn, open_with},
  };

  pub(crate) fn follow(monitor: &Monitor, folder: &tempfile::TempDir) -> Running {
    let path = folder.path().join("watcher");
    mako_files::rights::create_folder(&path).unwrap();
    let running = monitor.runtime.block_on(async {
      let running = Running::start(StateFile::new(&path), Updater::new()).unwrap();
      let (stop, _) = tokio::sync::mpsc::channel(1);
      tokio::spawn(Way::open(&path).await.unwrap().serve(running.handle(), stop));
      running
    });
    monitor.follow_watcher(path, Box::new(|| Ok(())));
    for _ in 0..500 {
      if monitor.waiting().unwrap().current {
        return running;
      }
      std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the watcher never came");
  }

  /// Two rules that name a destination which waits for its secret, and a watcher that has them.
  fn follow_rules(monitor: &Monitor, folder: &tempfile::TempDir, item: &Item<setup::Destination>) -> Running {
    monitor
      .update_settings(|s| {
        s.with_waiting(Waiting {
          destinations: vec![item.clone()],
          ..Waiting::default()
        })
      })
      .unwrap();
    let rules = ["One", "Two"].map(|name| {
      let rule = Rule::new(name, Condition::Update, RuleHosts::Every, vec![item.id()], None);
      Item::new(ItemId::random().unwrap(), rule)
    });
    let next = Replacement {
      destinations: vec![item.clone().map(setup::Destination::incomplete)],
      hosts: vec![],
      omitted: vec![],
      rules: rules.into(),
    };
    let now = Now {
      steady: std::time::Duration::ZERO,
      wall: mako_model::now(),
    };
    let path = folder.path().join("watcher");
    std::fs::create_dir(&path).unwrap();
    StateFile::new(&path).write(&next.apply(None, now).unwrap()).unwrap();
    follow(monitor, folder)
  }

  fn place() -> Item<setup::Destination> {
    Item::new(
      ItemId::random().unwrap(),
      setup::Destination {
        name: "Desk".into(),
        service: setup::Service::Webhook {
          header: Some("X-Test".into()),
        },
      },
    )
  }

  mod monitor {
    use super::*;

    mod complete_destination {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_forgets_a_finished_destination_before_it_can_be_removed() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let item = place();
        let id = item.id();
        monitor
          .update_settings(|s| {
            s.with_waiting(Waiting {
              destinations: vec![item.clone()],
              ..Waiting::default()
            })
          })
          .unwrap();
        assert_eq!(monitor.file.load().unwrap().waiting().destinations, [item]);
        assert!(!monitor.waiting().unwrap().current);
        let running = follow(&monitor, &folder);
        let value = Destination::new(
          "Desk",
          Service::Webhook {
            address: Some(Secret::new("https://example.org")),
            header: None,
          },
        );
        let mut change = monitor.complete_destination(id, value);
        let Some(ChangeNews::Saved(saved)) = monitor.runtime.block_on(change.next()) else {
          panic!("not saved")
        };
        assert_eq!(saved.item, id);
        assert!(monitor.file.load().unwrap().waiting().is_empty());
        monitor.runtime.block_on(running.stop());
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        let running = follow(&monitor, &folder);
        let mut change = monitor.change_watcher(Instruction::Edit(Edit::Destination(ItemEdit::Remove {
          id,
          version: saved.version.unwrap(),
          rules: vec![],
        })));
        assert!(matches!(
          monitor.runtime.block_on(change.next()),
          Some(ChangeNews::Saved(_))
        ));
        assert!(monitor.waiting().unwrap().waiting.is_empty());
        monitor.runtime.block_on(running.stop());
      }
    }

    mod omit {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_line_when_the_watcher_cannot_answer() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let item = place();
        let id = item.id();
        monitor
          .update_settings(|s| {
            s.with_waiting(Waiting {
              approvals: vec![id],
              destinations: vec![item.clone()],
              outside: true,
              ..Waiting::default()
            })
          })
          .unwrap();
        for what in [Omit::Approval(id), Omit::Outside] {
          monitor.runtime.block_on(monitor.omit(what)).unwrap();
        }
        assert!(matches!(
          monitor.runtime.block_on(monitor.omit(Omit::Destination(id))),
          Err(OmitError::Watcher(_))
        ));
        assert_eq!(
          monitor.file.load().unwrap().waiting(),
          &Waiting {
            destinations: vec![item],
            ..Waiting::default()
          }
        );
      }

      #[test]
      fn it_goes_on_after_another_change_with_the_rules_that_are_left() {
        let folder = tempfile::tempdir().unwrap();
        let mut monitor = open_with(&folder, &Arc::default());
        let item = place();
        let id = item.id();
        let running = follow_rules(&monitor, &folder, &item);
        let rules = |watcher: &crate::Watcher| watcher.shown().as_ref().unwrap().watching.setup.rules.clone();
        let old = monitor.watcher();
        let two = rules(&old).remove(1);
        assert_eq!(two.value().name(), "Two");
        // Another Mako changes the second rule, and this one has not heard of it when it starts.
        let value = Rule::new("Changed", Condition::AppTrouble, RuleHosts::Every, vec![id], None);
        let mut change = monitor.change_watcher(Instruction::Edit(Edit::Rule(ItemEdit::Replace {
          id: two.id(),
          value,
          version: two.version(),
        })));
        let Some(ChangeNews::Saved(changed)) = monitor.runtime.block_on(change.next()) else {
          panic!("not saved")
        };
        let followed = std::mem::replace(&mut monitor.watcher, Arc::new(Mutex::new(old)));
        let hear = async {
          while !rules(&lock(&followed))[0].value().destinations().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
          }
          let news = lock(&followed).clone();
          *lock(&monitor.watcher) = news;
        };
        let both = async { tokio::join!(monitor.omit(Omit::Destination(id)), hear) };
        let both = async { tokio::time::timeout(std::time::Duration::from_secs(20), both).await };
        let (first, ()) = monitor.runtime.block_on(both).unwrap();
        let Err(OmitError::Watcher(ChangeNews::Refused(EditRefusal::Moved(_)))) = first else {
          panic!("{first:?}")
        };
        assert_eq!(monitor.file.load().unwrap().waiting().destinations, [item]);
        monitor.watcher = followed;
        let half = rules(&monitor.watcher());
        assert!(half[0].value().destinations().is_empty());
        assert_eq!(half[1].value().destinations(), &[id]);

        monitor.runtime.block_on(monitor.omit(Omit::Destination(id))).unwrap();
        let done = rules(&monitor.watcher());
        assert_eq!(done[0], half[0]);
        assert_eq!(
          (done[1].id(), done[1].version()),
          (two.id(), changed.version.unwrap() + 1)
        );
        let value = Rule::new("Changed", Condition::AppTrouble, RuleHosts::Every, vec![], None);
        assert_eq!(*done[1].value(), value);
        assert!(monitor.file.load().unwrap().waiting().is_empty());
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_takes_the_destination_off_each_rule_before_it_forgets_it() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let item = place();
        let id = item.id();
        let running = follow_rules(&monitor, &folder, &item);
        monitor.runtime.block_on(monitor.omit(Omit::Destination(id))).unwrap();
        let watcher = monitor.watcher();
        let rules = &watcher.shown().as_ref().unwrap().watching.setup.rules;
        assert_eq!(rules.len(), 2);
        assert!(rules.iter().all(|item| item.value().destinations().is_empty()));
        assert!(monitor.file.load().unwrap().waiting().is_empty());
        monitor.runtime.block_on(running.stop());
      }
    }

    mod waiting {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_for_a_new_key_once_when_the_marks_are_damaged() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::new(StandIn::default());
        let nas = Host::new("box", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        keyring.save(&nas, "1-old").unwrap();
        let path = folder.path().join("config.toml");
        let file = File::new(Some(path.clone())).unwrap();
        let settings = Settings::default().with_host(nas.clone()).unwrap();
        file.save(&Settings::default(), &settings).unwrap();
        let sound = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("waiting = {{ keys = 'bad' }}\n{sound}")).unwrap();
        let monitor = open_with(&folder, &keyring);
        assert_eq!(monitor.waiting().unwrap().waiting.keys, [nas.id()]);
        let renamed = Host::new("other", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        monitor.edit_host("box", renamed.clone(), "").unwrap();
        assert_eq!(keyring.loads.load(Ordering::SeqCst), 0);
        monitor.edit_host("other", renamed, "1-new").unwrap();
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        assert!(monitor.waiting().unwrap().waiting.keys.is_empty());
      }

      #[test]
      fn it_ignores_a_damaged_list() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("config.toml"), "waiting = 'broken'\n").unwrap();
        assert!(
          open_with(&folder, &Arc::default())
            .waiting()
            .unwrap()
            .waiting
            .is_empty()
        );
      }

      #[test]
      fn it_never_reads_an_old_key_even_after_a_change_of_source_or_name() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::new(StandIn::default());
        let host = |name, source| Host::new(name, "127.0.0.1:1", source).unwrap();
        let nas = host("box", SourceType::TrueNas);
        let id = nas.id();
        keyring.save(&nas, "1-old").unwrap();
        keyring.is_locked.store(true, Ordering::SeqCst);
        let file = File::new(Some(folder.path().join("config.toml"))).unwrap();
        let settings = Settings::default()
          .with_host(nas.clone())
          .unwrap()
          .with_waiting(Waiting {
            keys: vec![id],
            ..Waiting::default()
          });
        file.save(&Settings::default(), &settings).unwrap();
        let monitor = open_with(&folder, &keyring);
        monitor.edit_host("box", host("box", SourceType::Agent), "").unwrap();
        assert!(monitor.waiting().unwrap().waiting.keys.is_empty());
        assert_eq!(file.load().unwrap().waiting().keys, [id]);
        monitor.edit_host("box", nas, "").unwrap();
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        let renamed = host("other", SourceType::TrueNas);
        monitor.edit_host("box", renamed.clone(), "").unwrap();
        assert_eq!(monitor.waiting().unwrap().waiting.keys, [id]);
        assert_eq!(keyring.loads.load(Ordering::SeqCst), 0);
        keyring.is_locked.store(false, Ordering::SeqCst);
        monitor.edit_host("other", renamed, "1-new").unwrap();
        assert!(file.load().unwrap().waiting().keys.is_empty());
      }
    }
  }
}
