//! What Mako knows about the approval that an agent gave it.

use mako_model::Offer;
use mako_sources::{Approval as Heard, KeyMissing, ProtectedRequests};

/// Whether the agent of a host approves this Mako, as far as Mako knows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Approval {
  /// The agent said so on the connection that is open now.
  Approved,
  Lost(LostApproval),
  #[default]
  Never,
  /// The agent approved this Mako, and Mako has not heard on this connection whether that still holds, or there is none.
  NotKnown,
}

/// What this connection with an agent said about approval. A new connection starts with nothing.
#[derive(Clone, Debug, Default)]
pub struct Link {
  offer: Option<Option<Offer>>,
  requests: ProtectedRequests,
  said: Option<Heard>,
}

impl Link {
  pub fn greet(&mut self, offer: Option<Offer>, requests: &ProtectedRequests) {
    self.offer = Some(offer);
    self.requests = requests.clone();
  }

  pub fn hear(&mut self, approval: &Heard) {
    self.said = Some(approval.clone());
  }

  /// Takes in that Mako has another key now than the one that the agent approved. What else is in the way stays.
  pub fn lose_key(&mut self) {
    if matches!(self.said, Some(Heard::Approved(_) | Heard::KeyMissing(_))) {
      self.said = Some(Heard::KeyMissing(KeyMissing::Other));
    }
  }

  pub const fn offering(&self) -> Offering {
    match (&self.said, self.offer) {
      (_, None) => Offering::NotHeard,
      (_, Some(None)) => Offering::OldAgent,
      (Some(Heard::OldTls), _) | (_, Some(Some(Offer::Unavailable))) => Offering::Unavailable,
      (_, Some(Some(Offer::Offered))) => Offering::Offered,
    }
  }

  /// Takes in that the agent has just taken the approval off its list.
  pub fn lose(&mut self) {
    if self.said.is_some() {
      self.said = Some(Heard::NotApproved);
    }
  }

  pub const fn requests(&self) -> &ProtectedRequests {
    &self.requests
  }

  /// How the approval stands for a host that has one.
  pub fn state(&self) -> Approval {
    let Some(said) = &self.said else {
      return Approval::NotKnown;
    };
    Approval::Lost(match said.clone() {
      Heard::Approved(_) => return Approval::Approved,
      Heard::CertificateChanged {
        known,
        presented,
      } => LostApproval::CertificateChanged {
        known,
        presented,
      },
      Heard::KeyMissing(KeyMissing::Damaged) => LostApproval::DamagedKey,
      Heard::KeyMissing(KeyMissing::Locked(reason)) => LostApproval::KeyringLocked(reason),
      Heard::KeyMissing(KeyMissing::None) => LostApproval::NoKey,
      Heard::KeyMissing(KeyMissing::Other) => LostApproval::AnotherKey,
      Heard::NotApproved => LostApproval::NotListed,
      Heard::NotOffered | Heard::OldTls => LostApproval::Unavailable,
      Heard::OldAgent => LostApproval::OldAgent,
    })
  }
}

/// Why an approval that Mako has does not hold.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LostApproval {
  /// The agent approved another key than the one that Mako has now.
  AnotherKey,
  /// Another certificate than the saved one shows, and Mako sends that agent nothing protected. `HostState::offering`
  /// says beside this whether that agent could approve.
  CertificateChanged {
    known: String,
    presented: String,
  },
  DamagedKey,
  /// The approval may be fine, and Mako cannot read its key to use it. This is what the keyring said.
  KeyringLocked(String),
  NoKey,
  /// The host no longer lists this Mako.
  NotListed,
  /// The agent is older than approval.
  OldAgent,
  /// The agent knows approval and cannot offer it now.
  Unavailable,
}

/// Whether an agent can approve a Mako.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offering {
  /// The agent has said nothing on this connection.
  NotHeard,
  Offered,
  /// The agent is too old for approval.
  OldAgent,
  /// The agent knows approval and cannot offer it now.
  Unavailable,
}
