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

/// Where more than the basics of a host stand: its processes, containers, docs and change log, readings faster than once
/// a second, and the order to update. What the agent sends says nothing about it, since something from before the end of
/// an approval can arrive late.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Details {
  /// The agent keeps them from this Mako, and the approval says why. That is `NotKnown` when the agent does not answer
  /// the proof. What came before stays.
  HeldBack,
  /// The agent has not said on this connection whether this Mako may have them, or there is no connection.
  NotDecided,
  /// The agent approved this Mako.
  Open,
  /// The agent gives them to anyone who can reach it, as every older one does.
  Unguarded,
}

/// What this connection with an agent said about approval. A new connection starts with nothing.
#[derive(Clone, Debug, Default)]
pub struct Link {
  /// Whether the agent guards the details, once it has greeted Mako.
  guards: Option<bool>,
  /// Whether its TLS is too old for approval.
  is_old_tls: bool,
  offer: Option<Option<Offer>>,
  requests: ProtectedRequests,
  said: Option<Heard>,
}

impl Link {
  /// Where the details stand for a host with this approval.
  pub const fn details(&self, approval: &Approval) -> Details {
    match (self.guards, approval) {
      (None, _) => Details::NotDecided,
      // Whatever another agent says about itself, it is not the one that approved this Mako.
      (
        _,
        Approval::Lost(LostApproval::CertificateChanged {
          ..
        }),
      ) => Details::HeldBack,
      (Some(false), _) => Details::Unguarded,
      (Some(true), Approval::Approved) => Details::Open,
      (Some(true), Approval::NotKnown) if self.said.is_none() => Details::NotDecided,
      // Without an approval Mako sends no proof, so there is nothing to wait for.
      (Some(true), Approval::Lost(_) | Approval::Never | Approval::NotKnown) => Details::HeldBack,
    }
  }

  /// Whether the agent greeted Mako and then did not answer the proof in time. A later answer ends this.
  pub const fn gave_no_answer(&self) -> bool {
    matches!(self.said, Some(Heard::NoAnswer))
  }

  pub fn greet(&mut self, guards: bool, offer: Option<Offer>, requests: &ProtectedRequests) {
    self.guards = Some(guards);
    self.offer = Some(offer);
    self.requests = requests.clone();
  }

  pub fn hear(&mut self, approval: &Heard) {
    self.is_old_tls = *approval == Heard::OldTls;
    // The other certificate says more, and came first.
    if !self.is_old_tls || !matches!(self.said, Some(Heard::CertificateChanged { .. })) {
      self.said = Some(approval.clone());
    }
  }

  /// Takes in that the agent has just taken the approval off its list.
  pub fn lose(&mut self) {
    if self.said.is_some() {
      self.said = Some(Heard::NotApproved);
    }
  }

  /// Takes in that Mako has another key now than the one that the agent approved. What else is in the way stays.
  pub fn lose_key(&mut self) {
    if matches!(self.said, Some(Heard::Approved(_) | Heard::KeyMissing(_))) {
      self.said = Some(Heard::KeyMissing(KeyMissing::Other));
    }
  }

  pub const fn offering(&self) -> Offering {
    match self.offer {
      None => Offering::NotHeard,
      Some(None) => Offering::OldAgent,
      Some(Some(Offer::Unavailable)) => Offering::Unavailable,
      Some(Some(Offer::Offered)) if self.is_old_tls => Offering::OldTls,
      Some(Some(Offer::Offered)) => Offering::Offered,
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
      Heard::NoAnswer => return Approval::NotKnown,
      Heard::NotApproved => LostApproval::NotListed,
      Heard::NotOffered => LostApproval::Unavailable,
      Heard::OldAgent => LostApproval::OldAgent,
      Heard::OldTls => LostApproval::OldTls,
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
  /// The connection uses a TLS older than 1.3, which nothing can tie a proof to.
  OldTls,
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
  /// The agent offers approval, and the connection uses a TLS that is too old for it.
  OldTls,
  /// The agent knows approval and cannot offer it now.
  Unavailable,
}
