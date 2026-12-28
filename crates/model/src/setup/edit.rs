use serde::{Deserialize, Serialize};

use super::{
  CheckError, Destination, Field, Item, ItemId, ListKind, Origin, Outside, Rule, ShownDestination, ShownHost,
};

/// One change to one part of the setup, as a Mako asks for it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
  Destination(ItemEdit<Destination>),
  Outside(ItemEdit<Outside>),
  Rule(ItemEdit<Rule>),
}

/// Why nothing of a change was done. It never holds a secret.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditRefusal {
  /// The watcher cannot write its file, so it keeps the setup that it has.
  CannotWrite,
  /// A field is wrong.
  Check(CheckError),
  /// The rule names a host or a destination that is gone.
  Gone { id: ItemId, list: ListKind },
  /// Somebody else changed the item meanwhile, or added the outside address first. This is what is there now, or
  /// nothing when it is gone.
  Moved(Option<ShownItem>),
  /// The saved secret in this field would go to a new place, so somebody has to enter it again.
  SecretAgain(Field),
  /// More rules name the item than the user saw. These are all that name it now.
  StillUsed(Vec<Item<Rule>>),
}

/// What to do with one item. The version is the one that the user saw when they began.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemEdit<T> {
  Add(T),
  Remove {
    id: ItemId,
    /// The rules that name this host or destination, as the user saw them. It leaves each of them.
    #[serde(default)]
    rules: Vec<ItemId>,
    version: u64,
  },
  /// A secret that is absent stays the one that is saved.
  Replace {
    id: ItemId,
    value: T,
    version: u64,
  },
}

/// One item of the setup as a Mako sees it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownItem {
  Destination(Item<ShownDestination>),
  Host(Item<ShownHost>),
  Outside(Item<Option<Origin>>),
  Rule(Item<Rule>),
}

impl ShownItem {
  pub const fn id(&self) -> ItemId {
    match self {
      Self::Destination(item) => item.id,
      Self::Host(item) => item.id,
      Self::Outside(item) => item.id,
      Self::Rule(item) => item.id,
    }
  }

  pub const fn version(&self) -> u64 {
    match self {
      Self::Destination(item) => item.version,
      Self::Host(item) => item.version,
      Self::Outside(item) => item.version,
      Self::Rule(item) => item.version,
    }
  }
}
