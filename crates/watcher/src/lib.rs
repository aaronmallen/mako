mod alerts;
pub mod call;
mod deliveries;
pub mod destination;
mod edit;
mod hosts;
pub mod message;
pub mod newest;
pub mod outside;
mod replacement;
mod running;
mod store;
mod watcher;

pub use alerts::{Alerts, Change, Now, Report};
pub use deliveries::{Deliveries, Job};
pub use edit::{Edited, edit, with_hosts};
pub use hosts::Hosts;
pub use replacement::{ReplaceError, Replacement};
pub use running::{Handle, MayAsk, Running};
pub use store::{StateFile, Storage};
pub use watcher::Watcher;

#[cfg(test)]
mod recorder;

#[cfg(any(test, feature = "stand-in"))]
pub use hosts::use_ssh;
