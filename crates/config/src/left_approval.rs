use mako_model::ApprovalId;
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

/// An approval that stays on an agent while Mako does not watch its host any more.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeftApproval {
  pub address: String,
  /// The name that the host had in Mako.
  pub host: String,
  pub id: ApprovalId,
  /// Whether it is there for sure. Otherwise it only may be.
  pub is_certain: bool,
}

/// Reads one value, or says in the log that somebody damaged it.
pub fn lenient<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
  let value = Lenient::deserialize(deserializer)?;
  Ok(value.known())
}

/// Reads a list, and leaves out what somebody damaged.
pub fn lenient_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<LeftApproval>, D::Error> {
  let list: Option<Vec<Lenient<LeftApproval>>> = lenient(deserializer)?;
  Ok(list.into_iter().flatten().filter_map(Lenient::known).collect())
}

/// What the file has in a place where Mako keeps an approval.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
  Known(T),
  Other(IgnoredAny),
}

impl<T> Lenient<T> {
  fn known(self) -> Option<T> {
    match self {
      Self::Known(value) => Some(value),
      Self::Other(_) => {
        log::warn!("an approval in the settings file is damaged, so it counts for nothing");
        None
      }
    }
  }
}
