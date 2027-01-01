//! The Makos that a person approved on this host.

use std::{
  collections::HashSet,
  io::{ErrorKind, Read},
  path::Path,
  sync::{Arc, Mutex},
};

use mako_files::{Saved, rights};
use mako_model::{ApprovalId, GaveUp, PublicKey, clean_name};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::folder::{Hold, Refusal};

pub const FILE: &str = "approvals.json";
/// Far more than any real list needs. A larger file is none.
const SIZE_LIMIT: u64 = 16 * 1024 * 1024;

/// One Mako that a person approved.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Approval {
  /// When that was, in milliseconds since 1970.
  pub at: i64,
  pub id: ApprovalId,
  /// Whether it counts no more, though the file still has it since that could not be saved.
  #[serde(skip)]
  pub is_taken_back: bool,
  pub key: PublicKey,
  pub name: String,
}

/// The one place that says whether a Mako is approved. Its clones share the list, and hold the folder together.
#[derive(Clone)]
pub struct Approvals {
  /// Lets one change at a time read the list, save it and put it in place.
  changing: Arc<Mutex<()>>,
  /// The key of each connection that has proven one.
  connected: Arc<Mutex<Vec<PublicKey>>>,
  grip: Arc<Grip>,
  list: watch::Sender<Vec<Approval>>,
}

impl Approvals {
  /// Reads the list in the folder that this agent holds. Without the folder or a sound list, nobody is approved.
  pub fn open(hold: Result<Hold, Refusal>) -> Self {
    let (hold, read) = match hold {
      Ok(hold) => {
        let list = read(&hold.folder);
        (Some(hold), list)
      }
      Err(refusal) => (None, Err(refusal)),
    };
    let (list, refusal) = match read {
      Ok(list) => (list, None),
      Err(refusal) => (Vec::new(), Some(refusal)),
    };
    Self {
      changing: Arc::default(),
      connected: Arc::default(),
      grip: Arc::new(Grip {
        hold,
        refusal,
      }),
      list: watch::Sender::new(list),
    }
  }

  /// Approves a Mako under an ID that `is_free`. It gives the ID of the approval that this one takes the place of. When
  /// it cannot save the list, it changes nothing and gives the reason.
  pub fn approve(&self, id: ApprovalId, key: PublicKey, name: &str) -> Result<Option<ApprovalId>, String> {
    let folder = self.grip.folder()?;
    let _changing = self.changing.lock().unwrap();
    let before = self.approved(&key);
    let mut list = self.list();
    list.retain(|approval| approval.key != key && !approval.is_taken_back);
    if list.iter().any(|approval| approval.id == id) {
      return Err("the ID is taken".into());
    }
    list.push(Approval {
      at: mako_model::now(),
      id,
      is_taken_back: false,
      key,
      name: clean_name(name),
    });
    if let Saved::Loose(_) = write(folder, &list).map_err(|error| reason(&error))? {
      // The old file could come back, so what was taken back stays until a later change is sure to last.
      list.extend(self.list().into_iter().filter(|approval| approval.is_taken_back));
    }
    self.list.send_replace(list);
    Ok(before)
  }

  /// The ID under which this key is approved now. Ask this again for each request, since the answer can change.
  pub fn approved(&self, key: &PublicKey) -> Option<ApprovalId> {
    let list = self.list.borrow();
    let approval = list
      .iter()
      .find(|approval| approval.key == *key && !approval.is_taken_back)?;
    Some(approval.id)
  }

  /// Counts a Mako as connected until the returned value goes.
  pub fn connect(&self, key: PublicKey) -> Presence {
    self.connected.lock().unwrap().push(key);
    Presence {
      connected: self.connected.clone(),
      key,
    }
  }

  /// Takes back the approval with this ID for the Mako that has this key, and never the one of another Mako.
  pub fn give_up(&self, id: ApprovalId, key: &PublicKey) -> GaveUp {
    let is_own = self
      .list
      .borrow()
      .iter()
      .any(|approval| approval.id == id && approval.key == *key);
    match is_own.then(|| self.take_back(id)).flatten() {
      None => GaveUp::NotListed {
        // Without a list to go by, the file may still hold it.
        is_saved: self.refusal().is_none(),
      },
      Some(TakenBack {
        approval,
        saved,
      }) if approval.is_taken_back => GaveUp::NotListed {
        is_saved: saved.is_ok(),
      },
      Some(TakenBack {
        approval,
        saved,
      }) => {
        eprintln!("mako-agent: approval given up by its Mako: {id} {}", approval.name);
        if let Err(unsaved) = &saved {
          unsaved.warn(id);
        }
        GaveUp::Gone {
          not_saved: saved.err().map(|unsaved| unsaved.to_string()),
        }
      }
    }
  }

  /// Whether a Mako with this key is connected now.
  pub fn is_connected(&self, key: &PublicKey) -> bool {
    self.connected.lock().unwrap().contains(key)
  }

  /// Whether no approval has this ID.
  pub fn is_free(&self, id: ApprovalId) -> bool {
    self.list.borrow().iter().all(|approval| approval.id != id)
  }

  /// Every approval, with those that could not be taken off the file yet.
  pub fn list(&self) -> Vec<Approval> {
    self.list.borrow().clone()
  }

  /// Why this agent offers no approval, or nothing when it does.
  pub fn refusal(&self) -> Option<&Refusal> {
    self.grip.refusal.as_ref()
  }

  /// Takes back the approval with this ID since a person on this host said so, and writes that into the log.
  pub fn revoke(&self, id: ApprovalId) -> Option<TakenBack> {
    let taken_back = self.take_back(id)?;
    let approval = &taken_back.approval;
    if !approval.is_taken_back {
      eprintln!("mako-agent: approval taken back on this host: {id} {}", approval.name);
    }
    if let Err(unsaved) = &taken_back.saved {
      unsaved.warn(id);
    }
    Some(taken_back)
  }

  /// Hears of each change to the list from now on.
  pub fn subscribe(&self) -> watch::Receiver<Vec<Approval>> {
    self.list.subscribe()
  }

  /// Takes back the approval with this ID, or gives nothing when there is none. It counts no more from here on, also
  /// when that is not sure to be saved. Then the entry stays with a mark, and this or any other change tries again.
  pub fn take_back(&self, id: ApprovalId) -> Option<TakenBack> {
    let folder = self.grip.folder().ok()?;
    let _changing = self.changing.lock().unwrap();
    let approval = self.list.borrow().iter().find(|approval| approval.id == id).cloned()?;
    self.list.send_modify(|list| {
      for approval in list.iter_mut().filter(|approval| approval.id == id) {
        approval.is_taken_back = true;
      }
    });
    let mut list = self.list();
    list.retain(|approval| !approval.is_taken_back);
    let saved = match write(folder, &list) {
      Ok(Saved::Kept) => Ok(()),
      Ok(Saved::Loose(error)) => Err(Unsaved::Loose(reason(&error))),
      Err(error) => Err(Unsaved::Failed(reason(&error))),
    };
    if saved.is_ok() {
      self.list.send_replace(list);
    }
    Some(TakenBack {
      approval,
      saved,
    })
  }
}

/// What the file holds. A later version can add fields, which this one ignores.
#[derive(Default, Deserialize, Serialize)]
struct Contents {
  approvals: Vec<Approval>,
}

/// What this agent has of its state folder.
struct Grip {
  hold: Option<Hold>,
  /// Why it offers no approval. It can hold the folder all the same, when the list is damaged.
  refusal: Option<Refusal>,
}

impl Grip {
  /// The folder to save the list in, or why there is none.
  fn folder(&self) -> Result<&Path, String> {
    match (&self.hold, &self.refusal) {
      (Some(hold), None) => Ok(&hold.folder),
      (_, refusal) => Err(refusal.as_ref().map(ToString::to_string).unwrap_or_default()),
    }
  }
}

/// The sign that a Mako is connected.
pub struct Presence {
  connected: Arc<Mutex<Vec<PublicKey>>>,
  key: PublicKey,
}

impl Drop for Presence {
  fn drop(&mut self) {
    let mut connected = self.connected.lock().unwrap();
    if let Some(index) = connected.iter().position(|key| *key == self.key) {
      connected.swap_remove(index);
    }
  }
}

/// An approval that counts no more.
#[derive(Debug)]
pub struct TakenBack {
  /// As it was before, so `is_taken_back` says whether it did not count then either.
  pub approval: Approval,
  /// Why the file has it or can have it again, if so. An agent that starts then would count it.
  pub saved: Result<(), Unsaved>,
}

/// Why it is not sure that the file lacks an approval which was taken back.
#[derive(Debug, thiserror::Error)]
pub enum Unsaved {
  #[error("{0}")]
  Failed(String),
  /// The file lacks it now, but a power cut could bring the old file back.
  #[error("the system does not confirm that the new list is on the disk ({0})")]
  Loose(String),
}

impl Unsaved {
  fn warn(&self, id: ApprovalId) {
    match self {
      Self::Failed(reason) => {
        eprintln!("mako-agent: could not save the approvals: {reason}. {id} would come back at the next start");
      }
      Self::Loose(_) => eprintln!("mako-agent: {self}. {id} could come back after a power cut"),
    }
  }
}

/// Reads the whole list, or nothing of it when any part is wrong.
pub fn read(folder: &Path) -> Result<Vec<Approval>, Refusal> {
  let path = folder.join(FILE);
  let unread = |error| Refusal::Unread(path.clone(), error);
  let file = match std::fs::File::open(&path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
    file => file.map_err(unread)?,
  };
  let rights = rights::read(&path).map_err(unread)?;
  if !rights.is_own || rights.is_written_by_others {
    return Err(Refusal::Damaged);
  }
  let mut text = Vec::new();
  let length = file.take(SIZE_LIMIT + 1).read_to_end(&mut text);
  if length.map_err(unread)? as u64 > SIZE_LIMIT {
    return Err(Refusal::Damaged);
  }
  let Contents {
    mut approvals,
  } = serde_json::from_slice(&text).map_err(|_| Refusal::Damaged)?;
  let (mut ids, mut keys) = (HashSet::new(), HashSet::new());
  for approval in &mut approvals {
    if !ids.insert(approval.id) || !keys.insert(approval.key) {
      return Err(Refusal::Damaged);
    }
    approval.name = clean_name(&approval.name);
  }
  Ok(approvals)
}

/// What the system said, as the end of a sentence.
pub fn reason(error: &std::io::Error) -> String {
  let text = error.to_string();
  let text = text.split(" (os error").next().unwrap_or_default();
  let mut letters = text.chars();
  letters
    .next()
    .map(|first| first.to_lowercase().chain(letters).collect())
    .unwrap_or_default()
}

/// The words of the file, which are never more than `read` takes.
fn encode(approvals: &[Approval], limit: u64) -> std::io::Result<Vec<u8>> {
  let contents = Contents {
    approvals: approvals.to_vec(),
  };
  let mut text = serde_json::to_vec_pretty(&contents)?;
  if text.len() as u64 > limit {
    text = serde_json::to_vec(&contents)?;
  }
  if text.len() as u64 > limit {
    return Err(std::io::Error::other("the list would be too long to read again"));
  }
  Ok(text)
}

fn write(folder: &Path, approvals: &[Approval]) -> std::io::Result<Saved> {
  mako_files::save(&folder.join(FILE), &encode(approvals, SIZE_LIMIT)?)
}

#[cfg(test)]
pub mod tests {
  use std::io::Write;

  use mako_files::rights::share;
  use mako_model::Key;

  use super::*;
  use crate::{folder, identity::Identity};

  /// Something in the way of the list, until it goes.
  pub struct Block {
    file: std::path::PathBuf,
    kept: std::path::PathBuf,
  }

  impl Drop for Block {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.file).unwrap();
      let _ = std::fs::rename(&self.kept, &self.file);
    }
  }

  /// A state folder that an agent has used before.
  pub struct Lab(tempfile::TempDir);

  impl Lab {
    pub fn new() -> Self {
      let lab = Self(tempfile::tempdir().unwrap());
      Identity::load(lab.0.path()).unwrap();
      lab
    }

    /// Lets no list be saved until the returned value goes.
    pub fn block(&self) -> Block {
      let file = self.0.path().join(FILE);
      let kept = file.with_extension("kept");
      let _ = std::fs::rename(&file, &kept);
      std::fs::create_dir_all(file.join("in the way")).unwrap();
      Block {
        file,
        kept,
      }
    }

    pub fn start(&self) -> Approvals {
      Approvals::open(folder::hold(self.0.path()))
    }

    fn write(&self, text: &str) {
      let path = self.0.path().join(FILE);
      let _ = std::fs::remove_file(&path);
      rights::create_file(&path).unwrap().write_all(text.as_bytes()).unwrap();
    }
  }

  fn id() -> ApprovalId {
    ApprovalId::random().unwrap()
  }

  fn key() -> PublicKey {
    *Key::random().unwrap().public()
  }

  mod approvals {
    use super::*;

    mod approve {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_nothing_when_it_cannot_save() {
        let lab = Lab::new();
        let approvals = lab.start();
        let (old, known) = (id(), key());
        approvals.approve(old, known, "desk").unwrap();
        let before = approvals.list();
        let block = lab.block();
        assert!(!approvals.approve(id(), known, "desk").unwrap_err().is_empty());
        approvals.approve(id(), key(), "laptop").unwrap_err();
        assert_eq!(approvals.list(), before);
        assert_eq!(approvals.approved(&known), Some(old));
        drop((block, approvals));
        assert_eq!(lab.start().list(), before);
      }

      #[test]
      fn it_keeps_changes_that_come_at_once() {
        let lab = Lab::new();
        let approvals = lab.start();
        let gone = id();
        approvals.approve(gone, key(), "old").unwrap();
        std::thread::scope(|scope| {
          for _ in 0..8 {
            scope.spawn(|| approvals.approve(id(), key(), "desk").unwrap());
          }
          scope.spawn(|| approvals.take_back(gone).unwrap().saved.unwrap());
        });
        let list = approvals.list();
        assert_eq!(list.len(), 8);
        drop(approvals);
        assert_eq!(lab.start().list(), list);
      }

      #[test]
      fn it_keeps_the_mako_after_a_restart() {
        let lab = Lab::new();
        let (first, known) = (id(), key());
        let approvals = lab.start();
        assert!(approvals.is_free(first));
        assert_eq!(approvals.approve(first, known, "desk\u{1b}[2J"), Ok(None));
        assert!(!approvals.is_free(first));
        assert_eq!(approvals.approved(&key()), None);
        drop(approvals);
        let approvals = lab.start();
        assert_eq!(approvals.approved(&known), Some(first));
        assert_eq!(approvals.list()[0].name, "desk[2J");
        let rights = rights::read(&lab.0.path().join(FILE)).unwrap();
        assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
      }

      #[test]
      fn it_puts_a_key_on_the_list_once() {
        let lab = Lab::new();
        let approvals = lab.start();
        let (first, second, known) = (id(), id(), key());
        approvals.approve(first, known, "desk").unwrap();
        assert_eq!(approvals.approve(second, known, "desk"), Ok(Some(first)));
        assert_eq!(approvals.approved(&known), Some(second));
        assert_eq!(approvals.list().len(), 1);
        approvals.approve(second, key(), "laptop").unwrap_err();
        assert_eq!(approvals.list().len(), 1);
      }
    }

    mod give_up {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_what_became_of_it() {
        let lab = Lab::new();
        let approvals = lab.start();
        let (one, known) = (id(), key());
        approvals.approve(one, known, "desk").unwrap();
        let not_listed = |is_saved| GaveUp::NotListed {
          is_saved,
        };
        // Neither an ID that is gone nor the approval of another Mako.
        assert_eq!(approvals.give_up(id(), &known), not_listed(true));
        assert_eq!(approvals.give_up(one, &key()), not_listed(true));
        assert_eq!(approvals.approved(&known), Some(one));
        let block = lab.block();
        let GaveUp::Gone {
          not_saved: Some(reason),
        } = approvals.give_up(one, &known)
        else {
          panic!("it was saved");
        };
        assert!(!reason.is_empty());
        assert_eq!(approvals.give_up(one, &known), not_listed(false));
        drop(block);
        assert_eq!(approvals.give_up(one, &known), not_listed(true));
        assert!(approvals.list().is_empty());
        let other = Approvals::open(Err(Refusal::Damaged));
        assert_eq!(other.give_up(one, &known), not_listed(false));
      }

      #[test]
      fn it_takes_off_an_approval_and_saves_that() {
        let lab = Lab::new();
        let approvals = lab.start();
        let (one, known, other) = (id(), key(), key());
        approvals.approve(one, known, "desk").unwrap();
        approvals.approve(id(), other, "laptop").unwrap();
        assert_eq!(
          approvals.give_up(one, &known),
          GaveUp::Gone {
            not_saved: None
          }
        );
        drop(approvals);
        let approvals = lab.start();
        assert_eq!(approvals.approved(&known), None);
        assert!(approvals.approved(&other).is_some());
      }
    }

    mod open {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_approves_nobody_with_a_damaged_list() {
        let (one, two) = (id(), key());
        let entry = |id: &str, key: &str| format!(r#"{{"at":1,"id":"{id}","key":"{key}","name":"desk"}}"#);
        let list = |entries: &[String]| format!(r#"{{"approvals":[{}]}}"#, entries.join(","));
        let text = |key: &PublicKey| serde_json::to_value(key).unwrap().as_str().unwrap().to_owned();
        let good = entry(&one.to_string(), &text(&two));
        for wrong in [
          String::new(),
          "{".into(),
          "{}".into(),
          list(&[good.clone(), entry("../../..", &text(&key()))]),
          list(&[good.clone(), entry("3fa9c21e", "abcd")]),
          list(&[good.clone(), entry(&one.to_string(), &text(&key()))]),
          list(&[good.clone(), entry(&id().to_string(), &text(&two))]),
          format!(
            "{}{}",
            list(std::slice::from_ref(&good)),
            " ".repeat(SIZE_LIMIT as usize)
          ),
        ] {
          let lab = Lab::new();
          lab.write(&wrong);
          let approvals = lab.start();
          assert!(matches!(approvals.refusal(), Some(Refusal::Damaged)));
          assert_eq!(approvals.approved(&two), None);
          approvals.approve(id(), key(), "desk").unwrap_err();
          assert!(approvals.take_back(one).is_none());
          assert_eq!(std::fs::read_to_string(lab.0.path().join(FILE)).unwrap(), wrong);
        }
      }

      #[test]
      fn it_approves_nobody_without_the_folder() {
        let lab = Lab::new();
        let known = key();
        let approvals = lab.start();
        approvals.approve(id(), known, "desk").unwrap();
        let other = Approvals::open(Err(Refusal::Busy(lab.0.path().into())));
        assert_eq!(other.approved(&known), None);
        assert!(other.approve(id(), key(), "laptop").is_err());
        assert!(other.list().is_empty());
      }

      #[test]
      fn it_ignores_fields_of_later_versions() {
        let lab = Lab::new();
        let (one, two) = (id(), key());
        let mut entry = serde_json::json!({"at": 1, "id": one, "key": two, "name": "desk"});
        entry["new"] = 1.into();
        lab.write(&serde_json::json!({"approvals": [entry], "new": {}}).to_string());
        assert_eq!(lab.start().approved(&two), Some(one));
      }

      #[test]
      fn it_says_that_it_cannot_read_a_list_and_leaves_that() {
        let lab = Lab::new();
        let (one, known) = (id(), key());
        lab.start().approve(one, known, "desk").unwrap();
        let block = lab.block();
        let approvals = lab.start();
        assert!(matches!(approvals.refusal(), Some(Refusal::Unread(..))));
        assert_eq!(approvals.approved(&known), None);
        approvals.approve(id(), key(), "laptop").unwrap_err();
        assert!(approvals.take_back(one).is_none());
        drop((approvals, block));
        assert_eq!(lab.start().approved(&known), Some(one));
      }

      #[test]
      fn it_takes_no_list_that_others_can_write() {
        let lab = Lab::new();
        let known = key();
        let approvals = lab.start();
        approvals.approve(id(), known, "desk").unwrap();
        drop(approvals);
        share(&lab.0.path().join(FILE), "w");
        let approvals = lab.start();
        assert!(matches!(approvals.refusal(), Some(Refusal::Damaged)));
        assert_eq!(approvals.approved(&known), None);
      }
    }

    mod subscribe {
      use super::*;

      #[test]
      fn it_hears_of_each_change() {
        let lab = Lab::new();
        let approvals = lab.start();
        let mut changes = approvals.subscribe();
        let one = id();
        approvals.approve(one, key(), "desk").unwrap();
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        approvals.take_back(one).unwrap();
        assert!(changes.has_changed().unwrap());
      }
    }

    mod take_back {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_comes_back_after_a_restart_when_it_was_not_saved() {
        let lab = Lab::new();
        let approvals = lab.start();
        let (one, known) = (id(), key());
        approvals.approve(one, known, "desk").unwrap();
        let block = lab.block();
        approvals.take_back(one).unwrap().saved.unwrap_err();
        drop((block, approvals));
        let approvals = lab.start();
        assert_eq!(approvals.approved(&known), Some(one));
        approvals.take_back(one).unwrap().saved.unwrap();
        drop(approvals);
        assert!(lab.start().list().is_empty());
      }

      #[test]
      fn it_counts_at_once_and_is_saved_later_when_it_cannot_be_saved() {
        let lab = Lab::new();
        let approvals = lab.start();
        let ids = [id(), id()];
        let keys = [key(), key()];
        for (id, key) in ids.into_iter().zip(keys) {
          approvals.approve(id, key, "desk").unwrap();
        }
        let block = lab.block();
        for (id, key) in ids.into_iter().zip(keys) {
          let taken = approvals.take_back(id).unwrap();
          assert!(taken.saved.is_err() && !taken.approval.is_taken_back);
          assert_eq!(approvals.approved(&key), None);
          assert!(!approvals.is_free(id));
        }
        // The same one again.
        let taken = approvals.take_back(ids[0]).unwrap();
        assert!(taken.saved.is_err() && taken.approval.is_taken_back);
        assert!(approvals.list().iter().all(|approval| approval.is_taken_back));
        drop(block);
        // Another change takes both off the file.
        approvals.approve(id(), key(), "laptop").unwrap();
        assert!(ids.into_iter().all(|id| approvals.is_free(id)));
        assert!(approvals.take_back(ids[0]).is_none());
        drop(approvals);
        assert_eq!(lab.start().list().len(), 1);
      }

      #[cfg(unix)]
      #[test]
      fn it_stays_until_the_system_confirms_that_the_new_list_is_on_the_disk() {
        use std::os::unix::fs::PermissionsExt;

        if rustix::process::geteuid().is_root() {
          return;
        }
        let lab = Lab::new();
        let approvals = lab.start();
        let (one, known) = (id(), key());
        approvals.approve(one, known, "desk").unwrap();
        let allow = |mode| std::fs::set_permissions(lab.0.path(), PermissionsExt::from_mode(mode)).unwrap();
        // The agent can still write there, but not open the folder to flush it.
        allow(0o300);
        let saved = approvals.take_back(one).unwrap().saved;
        approvals.approve(id(), key(), "laptop").unwrap();
        allow(0o700);
        assert!(matches!(saved, Err(Unsaved::Loose(_))));
        assert_eq!(approvals.approved(&known), None);
        assert!(!approvals.is_free(one));
        assert_eq!(read(lab.0.path()).unwrap().len(), 1);
        approvals.take_back(one).unwrap().saved.unwrap();
        assert!(approvals.is_free(one));
        assert_eq!(approvals.list().len(), 1);
      }
    }
  }

  mod encode {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_out_spaces_before_it_gives_up() {
      let lab = Lab::new();
      let approvals = lab.start();
      for _ in 0..3 {
        approvals.approve(id(), key(), "desk").unwrap();
      }
      let list = approvals.list();
      let pretty = encode(&list, SIZE_LIMIT).unwrap();
      let short = encode(&list, pretty.len() as u64 - 1).unwrap();
      assert!(short.len() < pretty.len());
      lab.write(std::str::from_utf8(&short).unwrap());
      assert_eq!(read(lab.0.path()).unwrap().len(), 3);
      assert_eq!(encode(&list, short.len() as u64).unwrap(), short);
      assert!(encode(&list, short.len() as u64 - 1).is_err());
    }
  }

  mod reason {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_as_the_end_of_a_sentence() {
      assert_eq!(
        reason(&std::io::Error::other("No space left on device (os error 28)")),
        "no space left on device"
      );
      assert_eq!(reason(&std::io::Error::other("")), "");
    }
  }
}
