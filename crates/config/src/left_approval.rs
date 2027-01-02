use mako_model::{ApprovalId, Bytes, KnownAgent};
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

/// An approval that stays on an agent while Mako does not watch its host any more.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LeftApproval {
  pub address: String,
  /// The certificate of the agent. A notice from 26.12.4 or older has none.
  #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
  pub certificate: Option<Bytes<32>>,
  /// The name that the host had in Mako.
  pub host: String,
  pub id: ApprovalId,
  /// The `id` of the key that the agent approved. It is there when the certificate is.
  #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
  pub key: Option<Bytes<32>>,
  pub why: LeftReason,
}

impl LeftApproval {
  /// Whether this is the approval that Mako has for a host at this address.
  pub fn is_used(&self, address: &str, known: &KnownAgent) -> bool {
    self.id == known.id && self.is_same_agent(known).unwrap_or(self.address == address)
  }

  /// Whether nothing is left on the host, now that the agent at this address says that it lists `known`. An agent lists
  /// one approval for each key, so a newer one takes the place of this one. Somebody can copy an agent to another
  /// computer, which then has a list of its own, so the address counts beside the certificate.
  pub fn is_settled(&self, address: &str, known: &KnownAgent) -> bool {
    self.address == address && self.is_same_agent(known).unwrap_or(self.id == known.id)
  }

  /// Whether the same agent approved the same key, or nothing when the notice does not say.
  fn is_same_agent(&self, known: &KnownAgent) -> Option<bool> {
    Some(self.certificate? == known.certificate && self.key? == known.key)
  }
}

/// Why an approval was left on its agent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftReason {
  /// The agent said that somebody confirmed the approval, and the user has not said whether that is so.
  Asked,
  /// The user forgot the approval while the agent did not answer whether it holds. Mako told the agent nothing.
  Forgotten,
  /// Mako told the agent to take the approval off, and the agent did not answer.
  NoAnswer,
  /// The agent took the approval off its list and could not save that.
  NotSaved,
  /// Mako could not tell the agent when the user removed the host.
  NotTold,
  /// Mako has another key now, and the host approved that one too.
  OldKey,
  /// The host reports in another way now.
  OtherSource,
  /// The user removed the host and left the approval.
  Removed,
  /// Mako tells the agent now to take the approval off. If this is still here after a start, Mako was closed meanwhile.
  Telling,
  /// A reason of a later version. It has to be the last one.
  #[serde(other)]
  Unknown,
}

impl LeftReason {
  /// Whether the approval is still there for sure. Otherwise it only may be.
  pub const fn is_certain(self) -> bool {
    matches!(self, Self::NotTold | Self::OtherSource | Self::Removed)
  }
}

/// What the file has in a place where Mako keeps an approval.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Lenient<T> {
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
