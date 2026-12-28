use std::{
  collections::{BTreeMap, BTreeSet},
  path::PathBuf,
};

use getset::Getters;
use serde::{Deserialize, Serialize};

/// What to do with docs that are under the name of a host and that this Mako did not put there.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
  KeepApart,
  Use,
}

/// What a Mako remembers about the docs of one host. It goes with the host, and with the folder that the user picked.
#[derive(Clone, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[serde(default)]
pub struct Record {
  pub(crate) answer: Option<Answer>,
  /// The name of its folder, once there is one.
  #[getset(get = "pub")]
  pub(crate) folder: Option<String>,
  /// The ID of its docs.
  pub(crate) id: String,
  /// The name of the host that the folder follows.
  pub(crate) name: String,
  /// The files that still have the name from before in them.
  pub(crate) renamed: BTreeSet<String>,
  /// The docs that were for another computer, until their folder has its last name.
  pub(crate) retired: Vec<Retired>,
  pub(crate) root: PathBuf,
  /// A checksum of each part of the facts that this Mako wrote last.
  pub(crate) written: BTreeMap<String, String>,
}

impl Record {
  /// Answers the question about docs that were there before.
  pub const fn answer(&mut self, answer: Answer) {
    self.answer = Some(answer);
  }

  /// Leaves the docs so far to the computer that this host was until now, and starts new ones.
  pub fn start_anew(&mut self, at: i64) {
    let old = std::mem::take(self);
    self.retired = old.retired;
    self.root = old.root;
    if let Some(folder) = old.folder {
      self.retired.push(Retired {
        at,
        folder,
        id: old.id,
        name: old.name,
      });
    }
  }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Retired {
  pub(crate) at: i64,
  pub(crate) folder: String,
  pub(crate) id: String,
  pub(crate) name: String,
}
