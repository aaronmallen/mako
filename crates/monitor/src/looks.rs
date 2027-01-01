//! Keeps what the looks at a host found, for its docs.

use mako_config::{Host, SourceType};
use mako_model::{Baseline, Entry, EntryKind, Look};
use mako_store::{Change, Error, Looked, Store};

use crate::{Computer, docs::read_record};

/// Starts the log of a host that was read before there was one, and starts it again when the docs have none of it. An
/// agent has a log of its own.
pub fn begin(store: &Store, host: &Host, is_again: bool) -> Result<(), Error> {
  let change = store.begin()?;
  let looked = current(&change, host)?;
  let Some(look) = looked.look().clone().filter(|_| host.source() != SourceType::Agent) else {
    return Ok(());
  };
  let (looked, found) = if looked.baseline().is_none() {
    let (baseline, found) = Baseline::default().compare(&look);
    (looked.with_baseline(Some(baseline)), found)
  } else if is_again {
    (looked, vec![Entry::new(EntryKind::Started, look.at(), look.at())])
  } else {
    return Ok(());
  };
  let (looked, found) = named(looked, found)?;
  change.keep_look(host.name(), &looked, &found)?;
  change.commit()
}

/// Forgets the inventory of a host whose agent does not look.
pub fn forget(store: &Store, host: &Host) -> Result<(), Error> {
  let change = store.begin()?;
  let looked = current(&change, host)?;
  if looked.look().is_none() {
    return Ok(());
  }
  let looked = looked
    .with_baseline(None)
    .with_look(None)
    .with_ports(None)
    .with_shown(None);
  change.keep_look(host.name(), &looked, &[])?;
  change.commit()
}

/// Keeps a look. Only an agent compares its looks itself. Without a log there is nothing to compare for, so the next
/// one starts at the look before it.
pub fn keep(store: &Store, host: &Host, look: Look, has_log: bool) -> Result<(), Error> {
  let change = store.begin()?;
  let looked = current(&change, host)?;
  let mut found = Vec::new();
  let mut baseline = None;
  if has_log && host.source() != SourceType::Agent {
    let before = looked.look().iter().filter(|_| looked.baseline().is_none());
    let mut next = looked.baseline().clone().unwrap_or_default();
    for look in before.chain([&look]) {
      let (compared, entries) = next.compare(look);
      next = compared;
      found.extend(entries);
    }
    baseline = Some(next);
  }
  let (looked, found) = named(with_look(looked, look).with_baseline(baseline), found)?;
  change.keep_look(host.name(), &looked, &found)?;
  change.commit()
}

/// Notes that an agent looked again and found the same.
pub fn keep_time(store: &Store, host: &Host, at: i64) -> Result<(), Error> {
  let change = store.begin()?;
  let looked = current(&change, host)?;
  let Some(look) = looked.look().clone() else {
    return Ok(());
  };
  change.keep_look(host.name(), &with_look(looked, look.with_at(at)), &[])?;
  change.commit()
}

/// What Mako knows from the looks at a host so far. A host with another address or source, also one that somebody
/// changed in the settings file, starts anew.
pub fn load(store: &Store, host: &Host) -> Result<Looked, Error> {
  Ok(at_origin(store.looked(host.name())?, host))
}

/// Takes a host to another address or source. Another computer starts anew, and its new docs too.
pub fn move_to(store: &Change, host: &Host, computer: Computer) -> Result<(), Error> {
  let name = host.name();
  if computer == Computer::Same {
    let looked = store.looked(name)?.with_origin(origin(host));
    return store.keep_look(name, &looked, &[]);
  }
  let files = store.files(name)?;
  let mut record = read_record(&files)?;
  store.forget_docs(name)?;
  if !files.is_empty() {
    record.start_anew(mako_model::now());
    store.keep_files(name, &serde_json::to_string(&record)?)?;
  }
  Ok(())
}

fn at_origin(looked: Looked, host: &Host) -> Looked {
  let origin = origin(host);
  if looked.origin() == &origin {
    looked
  } else {
    Looked::default().with_origin(origin)
  }
}

/// The same as `load`, while nobody else can change it. What Mako cannot read starts anew.
fn current(change: &Change, host: &Host) -> Result<Looked, Error> {
  let looked = change.looked(host.name()).or_else(|error| match error {
    Error::Json(_) => Ok(Looked::default()),
    error => Err(error),
  })?;
  Ok(at_origin(looked, host))
}

/// Gives each change that Mako found its name for good.
fn named(mut looked: Looked, found: Vec<Entry>) -> Result<(Looked, Vec<Entry>), Error> {
  if looked.series().is_empty() && !found.is_empty() {
    looked = looked.with_series(format!("m{}", mako_model::random_digits()?));
  }
  let first = looked.number() + 1;
  let found: Vec<Entry> = (first..)
    .zip(found)
    .map(|(number, entry)| entry.with_id(format!("{}-{number}", looked.series())))
    .collect();
  let number = looked.number() + found.len() as u32;
  Ok((looked.with_number(number), found))
}

fn origin(host: &Host) -> String {
  format!("{:?} {}", host.source(), host.address())
}

fn with_look(looked: Looked, look: Look) -> Looked {
  let ports = |look: &Look| look.inventory().ports().read().cloned();
  let before = looked.ports().clone();
  let before = before.or_else(|| looked.look().as_ref().and_then(ports));
  let shown = look
    .inventory()
    .shown_after(before.as_deref().unwrap_or_default(), looked.shown().as_ref());
  let ports = ports(&look).or(before);
  looked.with_look(Some(look)).with_ports(ports).with_shown(Some(shown))
}

#[cfg(test)]
mod tests {
  use mako_model::{Facts, Inventory, Part, Port, Protocol, Reach};

  use super::*;

  const HOUR: i64 = 3_600_000;

  fn host(source: SourceType, address: &str) -> Host {
    Host::new("pi", address, source).unwrap()
  }

  /// A look at a host with this kernel and one open port, the one of its number.
  fn look(hour: i64, kernel: &str, port: u16) -> Look {
    let facts = Facts::default().with_kernel(Part::Read(kernel.into()));
    let ports = Part::Read(vec![Port::new(port, Protocol::Tcp, Reach::Any)]);
    let inventory = Inventory::default().with_facts(facts).with_ports(ports);
    Look::new(hour * HOUR, inventory)
  }

  fn open(folder: &tempfile::TempDir) -> Store {
    Store::open(&folder.path().join("history.db")).unwrap()
  }

  /// The name, the times in hours and the lines of each change that waits.
  fn waiting(store: &Store) -> Vec<(String, i64, i64, Vec<String>)> {
    let entries = store.changes("pi").unwrap().into_iter();
    entries
      .map(|(_, entry)| {
        let number = entry.id().rsplit_once('-').unwrap().1.to_owned();
        let lines = match entry.kind() {
          EntryKind::Started => vec!["started".into()],
          _ => entry.lines().iter().map(|line| line.text().clone()).collect(),
        };
        (number, entry.from() / HOUR, entry.to() / HOUR, lines)
      })
      .collect()
  }

  mod forget {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_forgets_the_inventory_alone() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      let pi = host(SourceType::Agent, "pi.lan");
      forget(&store, &pi).unwrap();
      keep(&store, &pi, look(1, "6.1", 22), true).unwrap();
      forget(&store, &pi).unwrap();
      let looked = load(&store, &pi).unwrap();
      assert_eq!(looked.look(), &None);
      assert_eq!(looked.origin(), "Agent pi.lan");
    }
  }

  mod keep {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_compares_with_the_look_from_before_a_restart() {
      for source in [SourceType::Ssh, SourceType::TrueNas, SourceType::Local] {
        let folder = tempfile::tempdir().unwrap();
        let pi = host(source, if source == SourceType::Local { "" } else { "pi.lan" });
        keep(&open(&folder), &pi, look(1, "6.1", 22), true).unwrap();
        keep(&open(&folder), &pi, look(2, "6.1", 22), true).unwrap();
        // A port that comes needs two looks, and what the first one saw stays through the restart.
        keep(&open(&folder), &pi, look(3, "6.2", 80), true).unwrap();
        keep(&open(&folder), &pi, look(4, "6.2", 80), true).unwrap();
        let store = open(&folder);
        let row = |number: &str, from, to, lines: &[&str]| {
          let lines = lines.iter().map(ToString::to_string).collect();
          (number.to_owned(), from, to, lines)
        };
        assert_eq!(
          waiting(&store),
          [
            row("1", 1, 1, &["started"]),
            row("2", 2, 3, &["Kernel: 6.1 → 6.2"]),
            row(
              "3",
              2,
              3,
              &[
                "Port closed: 22/tcp, program not known",
                "Port opened: 80/tcp, program not known"
              ]
            ),
          ]
        );
        let looked = load(&store, &pi).unwrap();
        assert_eq!(looked.look(), &Some(look(4, "6.2", 80)));
        assert!(looked.series().starts_with('m') && looked.series().len() == 13);
      }
    }

    #[test]
    fn it_counts_a_look_that_could_not_read_the_ports_as_no_look_at_them() {
      let failed = |hour: i64| Look::new(hour * HOUR, Inventory::default().with_ports(Part::Failed("no".into())));
      let looks = [
        (look(1, "6.1", 22), 22),
        (look(2, "6.1", 22), 22),
        (failed(3), 22),
        // 80 is new here, and 22 is gone for the first time.
        (look(4, "6.1", 80), 22),
        (failed(5), 22),
        (failed(6), 22),
        (look(7, "6.1", 80), 80),
      ];
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      let pi = host(SourceType::Ssh, "pi.lan");
      for (look, port) in looks {
        let at = look.at() / HOUR;
        keep(&store, &pi, look, true).unwrap();
        let shown = load(&store, &pi).unwrap().shown().clone().unwrap();
        let ports: Vec<_> = shown.ports().read().unwrap().iter().map(Port::number).collect();
        assert_eq!(ports, [port], "{at}");
      }
    }

    #[test]
    fn it_keeps_no_changes_until_there_is_a_log() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      let pi = host(SourceType::Ssh, "pi.lan");
      for hour in 1..4 {
        keep(&store, &pi, look(hour, &format!("6.{hour}"), 22), false).unwrap();
      }
      assert_eq!(waiting(&store), []);
      keep(&store, &pi, look(4, "6.4", 22), true).unwrap();
      let lines = waiting(&store)
        .into_iter()
        .map(|(.., from, to, lines)| (from, to, lines));
      assert_eq!(
        lines.collect::<Vec<_>>(),
        [
          (3, 3, vec!["started".to_owned()]),
          (3, 4, vec!["Kernel: 6.3 → 6.4".to_owned()]),
        ]
      );
    }

    #[test]
    fn it_leaves_the_looks_of_an_agent_to_the_agent() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      let pi = host(SourceType::Agent, "pi.lan");
      keep(&store, &pi, look(1, "6.1", 22), true).unwrap();
      keep(&store, &pi, look(2, "6.2", 22), true).unwrap();
      assert_eq!(waiting(&store), []);
      keep_time(&store, &pi, 3 * HOUR).unwrap();
      assert_eq!(load(&store, &pi).unwrap().look(), &Some(look(3, "6.2", 22)));
    }

    #[test]
    fn it_logs_nothing_between_two_computers() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      keep(&store, &host(SourceType::Ssh, "pi.lan"), look(1, "6.1", 22), true).unwrap();
      for (at, other) in [
        host(SourceType::Ssh, "other.lan"),
        host(SourceType::TrueNas, "other.lan"),
      ]
      .iter()
      .enumerate()
      {
        assert_eq!(load(&store, other).unwrap().look(), &None);
        keep(&store, other, look(2, "7.0", 22), true).unwrap();
        let waiting = waiting(&store);
        assert_eq!(waiting.len(), at + 2);
        assert_eq!(waiting.last().unwrap().3, ["started"]);
      }
    }

    #[test]
    fn it_takes_up_a_look_that_it_could_not_keep_with_the_next() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      let pi = host(SourceType::Ssh, "pi.lan");
      keep(&store, &pi, look(1, "6.1", 22), true).unwrap();
      let other = rusqlite::Connection::open(folder.path().join("history.db")).unwrap();
      other
        .execute_batch(
          "CREATE TRIGGER full BEFORE INSERT ON changes
           BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END",
        )
        .unwrap();
      assert!(keep(&store, &pi, look(2, "6.2", 22), true).is_err());
      other.execute_batch("DROP TRIGGER full").unwrap();
      keep(&store, &pi, look(3, "6.2", 22), true).unwrap();
      assert_eq!(waiting(&store)[1].1..=waiting(&store)[1].2, 1..=3);
    }
  }
  mod move_to {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_starts_a_record_anew_and_leaves_a_broken_one() {
      let folder = tempfile::tempdir().unwrap();
      let store = open(&folder);
      for (before, retires) in [("{", None), ("", Some(0)), (r#"{"folder":"pi"}"#, Some(1))] {
        let saved = store.files("pi").unwrap();
        assert!(store.keep_files("pi", &saved, before).unwrap());
        let change = store.begin().unwrap();
        let result = move_to(&change, &host(SourceType::Ssh, "new.lan"), Computer::New);
        change.commit().unwrap();
        assert_eq!(result.is_ok(), retires.is_some());
        let after = store.files("pi").unwrap();
        match retires {
          None => assert_eq!(after, before),
          Some(count) => assert_eq!(after.matches(r#""folder":"pi""#).count(), count),
        }
      }
    }
  }
}
