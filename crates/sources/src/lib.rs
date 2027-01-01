mod agent;
mod approval;
mod approval_request;
mod connect;
mod error;
mod event;
mod local;
mod pace;
mod ping;
mod source;
mod ssh;
mod tls;
mod truenas;

#[cfg(feature = "stand-in")]
pub use agent::stand_in as agent_stand_in;
pub use approval::{Approval, AskKey, KeyMissing, NotSent, ProtectedError, ProtectedRequests};
pub use approval_request::{ApprovalRequest, Cancel, RequestEnd};
pub use error::Error;
pub use event::{Event, Stop};
pub use source::{Looks, MOST_EVENTS, Source};
#[cfg(all(feature = "stand-in", unix))]
pub use ssh::stand_in as ssh_stand_in;
#[cfg(feature = "stand-in")]
pub use truenas::stand_in;
pub use truenas::{
  new_key::{KeyError, NewKey, key_name},
  sign_in::{Session, SignIn, SignInError, Step},
};

#[cfg(any(test, feature = "stand-in"))]
pub mod changes;
#[cfg(test)]
mod clock;
#[cfg(test)]
mod recorder;
