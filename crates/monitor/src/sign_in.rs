//! Adds a TrueNAS host, or repairs one, by signing in and making a key.

use mako_config::{Host, SourceType};
use mako_sources::{Event, KeyError, NewKey, Session, SignIn, SignInError, Step};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::{
  Error, Monitor,
  monitor::{LeftKey, lock, saved_token},
};

/// A host as it was when the sign-in began.
struct Before {
  certificate: Option<String>,
  host: Host,
  token: Option<Zeroizing<String>>,
}

/// Ends a sign-in from another thread. Clones end the same one.
#[derive(Clone, Debug)]
pub struct Cancel(watch::Sender<bool>);

impl Cancel {
  pub fn cancel(&self) {
    self.0.send_replace(true);
  }

  fn is_cancelled(&self) -> bool {
    *self.0.borrow()
  }

  async fn wait(&self) {
    // This holds a sender, so the channel stays open.
    let _ = self.0.subscribe().wait_for(|is_cancelled| *is_cancelled).await;
  }
}

impl Default for Cancel {
  fn default() -> Self {
    Self(watch::Sender::new(false))
  }
}

#[derive(Debug, thiserror::Error)]
pub enum Cause {
  #[error("You cancelled the sign-in.")]
  Cancelled,
  #[error(transparent)]
  Host(#[from] Error),
  #[error("This host was changed while you signed in, so Mako saved nothing. Sign in again.")]
  HostChanged,
  #[error(transparent)]
  Key(#[from] KeyError),
  #[error(transparent)]
  SignIn(#[from] SignInError),
}

impl Monitor {
  /// Sends a two-factor code. After a wrong one, `pending` can take another. This returns what `Progress::Done` holds.
  pub fn send_code(&self, pending: &mut Pending, code: Zeroizing<String>) -> Result<Option<LeftKey>, SignInFailed> {
    let Pending {
      plan,
      sign_in,
    } = pending;
    let session = self.runtime.block_on(async {
      tokio::select! {
        () = plan.cancel.wait() => Err(Cause::Cancelled),
        session = sign_in.send_code(code) => Ok(session?),
      }
    });
    match session {
      Ok(session) => self.save_key(plan, session),
      Err(cause) => Err(self.report(plan, cause)),
    }
  }

  /// Signs in to TrueNAS, makes a key and saves the host with it, in the place of `name` or as a new one. This waits for
  /// TrueNAS, and other changes to hosts go on meanwhile.
  pub fn sign_in(
    &self,
    name: Option<&str>,
    host: Host,
    username: &str,
    password: Zeroizing<String>,
    cancel: Cancel,
  ) -> Result<Progress, SignInFailed> {
    let settings = self.settings();
    match name {
      Some(name) => settings.with_changed_host(name, host.clone()),
      None => settings.with_host(host.clone()),
    }
    .map_err(Error::from)?;
    let before = name.map(|name| self.before(name)).transpose()?;
    let known = self.host_at(&host);
    let certificate = match &known {
      Some(known) => self.store.certificate(known.name()).map_err(Error::from)?,
      None => None,
    };
    let plan = Plan {
      before,
      cancel,
      host,
    };
    let target = plan.host.target();
    let step = self.runtime.block_on(async {
      tokio::select! {
        () = plan.cancel.wait() => Err(Cause::Cancelled),
        step = SignIn::start(&target, username, password, certificate) => Ok(step?),
      }
    });
    match step {
      Ok(Step::Code(sign_in)) => Ok(Progress::Code(Box::new(Pending {
        plan,
        sign_in,
      }))),
      Ok(Step::Done(session)) => self.save_key(&plan, session).map(Progress::Done),
      Err(cause) => Err(self.report(&plan, cause)),
    }
  }

  fn before(&self, name: &str) -> Result<Before, Error> {
    let settings = self.settings();
    let host = settings.hosts().iter().find(|host| host.name() == name).cloned();
    let host = host.ok_or_else(|| mako_config::Error::Invalid(format!("There is no host named {name}.")))?;
    Ok(Before {
      certificate: self.store.certificate(name)?,
      token: saved_token(&*self.keyring, &host)?,
      host,
    })
  }

  /// The TrueNAS host in the list that has the same address as this one.
  fn host_at(&self, host: &Host) -> Option<Host> {
    let url = host.url().ok()?;
    let settings = self.settings();
    let mut hosts = settings.hosts().iter();
    hosts
      .find(|known| known.source() == SourceType::TrueNas && known.url().is_ok_and(|known| known == url))
      .cloned()
  }

  /// Whether nothing that the sign-in relied on has changed.
  fn is_unchanged(&self, before: &Before, certificate: &str) -> Result<bool, Error> {
    let settings = self.settings();
    let Some(now) = settings.hosts().iter().find(|host| host.name() == before.host.name()) else {
      return Ok(false);
    };
    if now.source() != before.host.source() || now.address() != before.host.address() {
      return Ok(false);
    }
    let saved = self.store.certificate(now.name())?;
    // The watch may have met the same certificate for the first time meanwhile.
    let is_same =
      saved == before.certificate || (before.certificate.is_none() && saved.as_deref() == Some(certificate));
    Ok(is_same && saved_token(&*self.keyring, now)? == before.token)
  }

  /// Turns a cause into what the caller gets. A host that shows another certificate also says so in the list.
  fn report(&self, plan: &Plan, cause: Cause) -> SignInFailed {
    if let Cause::SignIn(SignInError::Connection(mako_sources::Error::CertificateChanged {
      known,
      presented,
    })) = &cause
      && let Some(host) = self.host_at(&plan.host)
    {
      let changed = Event::CertificateChanged {
        known: known.clone(),
        presented: presented.clone(),
      };
      let shown = self.change(|| {
        // The next connection checks the certificate for itself.
        self.stop_watch(host.name());
        for watch in self.watches().iter() {
          let mut state = lock(&watch.state);
          if state.host().name() == host.name() {
            state.apply(&changed);
          }
        }
        Ok(())
      });
      if let Err(error) = shown {
        log::error!("{}: {error}", host.name());
      }
    }
    cause.into()
  }

  /// Makes a key and saves the host with it. A key that is not saved is deleted in TrueNAS again.
  fn save_key(&self, plan: &Plan, mut session: Session) -> Result<Option<LeftKey>, SignInFailed> {
    if plan.cancel.is_cancelled() {
      return Err(Cause::Cancelled.into());
    }
    // From here on nothing cuts the call short, because a key without an answer may stay in TrueNAS.
    let key = self
      .runtime
      .block_on(session.make_key(&mako_collector::computer_name()))?;
    let cause = match self.change(|| Ok(self.save_signed_in(plan, &key))) {
      Ok(Ok(replaced)) => return Ok(replaced),
      Ok(Err(cause)) => cause,
      Err(error) => error.into(),
    };
    let left = self.runtime.block_on(session.delete_key(&key)).err().map(|_| LeftKey {
      address: key.address().clone(),
      name: key.name().clone(),
    });
    Err(SignInFailed {
      cause: Box::new(cause),
      left,
    })
  }

  fn save_signed_in(&self, plan: &Plan, key: &NewKey) -> Result<Option<LeftKey>, Cause> {
    if plan.cancel.is_cancelled() {
      return Err(Cause::Cancelled);
    }
    let host = plan
      .host
      .clone()
      .with_key_name(Some(key.name().clone()))
      .with_key_owner(Some(key.owner().clone()));
    let certificate = Some(key.certificate().as_str());
    let Some(before) = &plan.before else {
      self.add(host, key.key(), certificate)?;
      return Ok(None);
    };
    if !self.is_unchanged(before, key.certificate())? {
      return Err(Cause::HostChanged);
    }
    Ok(self.edit(before.host.name(), host, key.key(), certificate)?)
  }
}

/// A sign-in that waits for a code.
#[derive(Debug)]
pub struct Pending {
  plan: Plan,
  sign_in: SignIn,
}

impl Pending {
  /// How many codes TrueNAS can still get before the sign-in has to start again.
  pub fn tries_left(&self) -> u8 {
    self.sign_in.tries_left()
  }
}

/// What to save after the sign-in, and what must still be true then.
struct Plan {
  before: Option<Before>,
  cancel: Cancel,
  host: Host,
}

impl std::fmt::Debug for Plan {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter
      .debug_struct("Plan")
      .field("host", &self.host)
      .finish_non_exhaustive()
  }
}

#[derive(Debug)]
pub enum Progress {
  /// The account has two-factor login. `Monitor::send_code` goes on from here, and dropping this ends the sign-in.
  Code(Box<Pending>),
  /// The host is saved. This holds the key that it used before, if Mako made that one too.
  Done(Option<LeftKey>),
}

#[derive(Debug, thiserror::Error)]
#[error("{cause}")]
pub struct SignInFailed {
  pub cause: Box<Cause>,
  /// A key that Mako made and that may still be in TrueNAS.
  pub left: Option<LeftKey>,
}

impl<E: Into<Cause>> From<E> for SignInFailed {
  fn from(cause: E) -> Self {
    let cause = cause.into();
    let left = match &cause {
      Cause::Key(KeyError::MayRemain {
        address,
        name,
      }) => Some(LeftKey {
        address: address.clone(),
        name: name.clone(),
      }),
      _ => None,
    };
    Self {
      cause: Box::new(cause),
      left,
    }
  }
}

/// The name of the key that a sign-in on this computer makes. TrueNAS may already have one, and then a number follows.
pub fn key_name() -> String {
  mako_sources::key_name(&mako_collector::computer_name(), 1)
}
