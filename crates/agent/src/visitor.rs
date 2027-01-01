//! Who is at the other end of a connection, and what this Mako may ask for.

use mako_model::{ApprovalId, Bytes, Outcome, Protected, PublicKey, Purpose, Refused, Standing};
use tokio::sync::watch;

use crate::approvals::{Approval, Approvals, Presence};

/// A Mako that may have what it asked for. Only `Visitor::check` makes one, so no protected request gets around it.
struct Admitted {
  key: PublicKey,
}

/// A Mako that is connected.
pub struct Visitor {
  approvals: Approvals,
  /// Hears of each change to the list since the connection began.
  changes: watch::Receiver<Vec<Approval>>,
  /// The bytes that belong to this connection alone, or nothing on a TLS that has none.
  connection: Option<[u8; 32]>,
  /// The key that this Mako has proven.
  key: Option<PublicKey>,
  presence: Option<Presence>,
  /// The approval that this Mako heard of last.
  told: Option<ApprovalId>,
}

impl Visitor {
  pub fn new(approvals: &Approvals, connection: Option<[u8; 32]>) -> Self {
    Self {
      approvals: approvals.clone(),
      changes: approvals.subscribe(),
      connection,
      key: None,
      presence: None,
      told: None,
    }
  }

  /// Does what a protected request asks, or says why not.
  pub async fn ask(&self, request: Protected, ticket: u64) -> Outcome {
    match self.check(&request) {
      Ok(admitted) => self.carry_out(request, ticket, admitted).await,
      Err(refused) => Outcome::Refused(refused),
    }
  }

  /// Whether this Mako is approved now. Ask again for each thing that it may have, since the answer can change.
  pub fn is_approved(&self) -> bool {
    self.key.is_some_and(|key| self.approvals.approved(&key).is_some())
  }

  /// Waits until this Mako is not approved. It holds no borrow, so that the connection can wait for `news` meanwhile.
  pub fn loss(&self) -> impl Future<Output = ()> + use<> {
    let (approvals, mut changes, key) = (self.approvals.clone(), self.changes.clone(), self.key);
    async move {
      while key.is_some_and(|key| approvals.approved(&key).is_some()) {
        if changes.changed().await.is_err() {
          std::future::pending::<()>().await;
        }
      }
    }
  }

  /// Waits until this Mako gets or loses its approval. It never ends for one that has proven nothing.
  pub async fn news(&mut self) -> Standing {
    loop {
      if self.changes.changed().await.is_err() {
        std::future::pending::<()>().await;
      }
      let Some(key) = self.key else {
        continue;
      };
      let approval = self.approvals.approved(&key);
      if approval != self.told {
        self.told = approval;
        return standing(approval);
      }
    }
  }

  /// Takes the proof that this Mako has a key, once for each connection.
  pub fn prove(&mut self, key: PublicKey, proof: &Bytes<64>) -> Standing {
    let Some(connection) = &self.connection else {
      return Standing::OldTls;
    };
    if self.key.is_some() {
      return Standing::SecondProof;
    }
    if !key.is_proven(Purpose::Connect, connection, proof) {
      return Standing::WrongProof;
    }
    self.key = Some(key);
    self.presence = Some(self.approvals.connect(key));
    self.told = self.approvals.approved(&key);
    standing(self.told)
  }

  /// Every kind of protected request has its code here, behind the check.
  async fn carry_out(&self, request: Protected, ticket: u64, admitted: Admitted) -> Outcome {
    #[cfg(not(test))]
    let _ = ticket;
    match request {
      Protected::GiveUp {
        id,
      } => {
        let approvals = self.approvals.clone();
        let given_up = tokio::task::spawn_blocking(move || approvals.give_up(id, &admitted.key)).await;
        given_up.map_or(Outcome::Refused(Refused::Other), Outcome::GaveUp)
      }
      #[cfg(test)]
      Protected::Unknown if ticket == tests::HARMLESS => Outcome::Done,
      Protected::Unknown => Outcome::Refused(Refused::UnknownRequest),
    }
  }

  /// Looks at the list again for each request, so that an approval ends as soon as somebody takes it back.
  fn check(&self, request: &Protected) -> Result<Admitted, Refused> {
    let key = self.key.ok_or(Refused::NoProof)?;
    // This one takes off only an approval of the sender. A Mako that is off the list learns from it that this is so.
    let is_giving_up = matches!(request, Protected::GiveUp { .. });
    if !is_giving_up && self.approvals.approved(&key).is_none() {
      return Err(Refused::NotApproved);
    }
    Ok(Admitted {
      key,
    })
  }
}

fn standing(approval: Option<ApprovalId>) -> Standing {
  approval.map_or(Standing::NotApproved, |id| Standing::Approved {
    id,
  })
}

#[cfg(test)]
pub mod tests {
  use mako_model::Key;

  use super::*;
  use crate::{folder, identity::Identity};

  const CONNECTION: [u8; 32] = [5; 32];
  /// The number of a protected request that does nothing, and that no release knows.
  pub const HARMLESS: u64 = 1 << 63;

  /// A list of approvals and the folder that holds it.
  fn list() -> (tempfile::TempDir, Approvals) {
    let folder = tempfile::tempdir().unwrap();
    Identity::load(folder.path()).unwrap();
    let approvals = Approvals::open(folder::hold(folder.path()));
    (folder, approvals)
  }

  mod visitor {
    use super::*;

    mod news {
      use pretty_assertions::assert_eq;

      use super::*;

      /// The connection listens for changes only after it has sent the answer to the proof.
      #[tokio::test]
      async fn it_loses_no_change_after_the_proof() {
        let (_folder, approvals) = list();
        let (id, key) = (ApprovalId::random().unwrap(), Key::random().unwrap());
        approvals.approve(id, *key.public(), "desk").unwrap();
        let mut visitor = Visitor::new(&approvals, Some(CONNECTION));
        let proof = key.prove(Purpose::Connect, &CONNECTION).unwrap();
        let approved = Standing::Approved {
          id,
        };
        assert_eq!(visitor.prove(*key.public(), &proof), approved);
        approvals.take_back(id).unwrap();
        assert_eq!(visitor.news().await, Standing::NotApproved);
      }
    }

    mod prove {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_none_without_the_bytes_of_the_connection() {
        let (_folder, approvals) = list();
        let key = Key::random().unwrap();
        let proof = key.prove(Purpose::Connect, &CONNECTION).unwrap();
        let mut visitor = Visitor::new(&approvals, None);
        assert_eq!(visitor.prove(*key.public(), &proof), Standing::OldTls);
        assert!(matches!(visitor.check(&Protected::Unknown), Err(Refused::NoProof)));
      }
    }
  }
}
