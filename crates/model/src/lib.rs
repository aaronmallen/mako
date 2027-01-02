mod alert;
mod approval;
mod baseline;
mod cause;
mod entry;
mod health;
mod inventory;
mod metric;
mod names;
mod protocol;
mod random;
mod reading;
mod secret;
mod setup;
mod snapshot;
mod target;
mod temperature;
mod token;
mod watching;

pub use alert::{Alert, AlertId, DownReason, Trouble};
pub use approval::{
  ApprovalError, ApprovalId, Bytes, Code, Introduction, Key, KnownAgent, PublicKey, Purpose, clean, clean_name,
};
pub use baseline::Baseline;
pub use cause::Cause;
pub use entry::{Entry, EntryKind, Line, Sign};
pub use health::{Contact, HostHealth, Reported, Reports};
pub use inventory::{Container, Disk, Facts, Inventory, Look, Package, Part, Port, Protocol, Reach, Source, size};
pub use metric::Metric;
pub use protocol::{
  Asking, CONNECTION_LABEL, Ending, GaveUp, Offer, Outcome, Protected, Refused, Request, Response, Standing, Update,
  UpdateOrders, UpdateState,
};
pub use random::random_digits;
pub use reading::{Averager, Reading};
pub use secret::Secret;
pub use setup::{
  CheckError, Condition, Destination, Dsn, Edit, EditRefusal, Field, Header, HostSource, Item, ItemEdit, ItemId,
  Limits, ListKind, NAME, Named, Origin, Outside, Problem, Region, Rule, RuleHosts, RuleMetric, Sensor, Service,
  ServiceKind, Setup, ShownDestination, ShownHost, ShownItem, ShownService, ShownSetup, ShownSource, Starter,
  WatchedHost, check_name,
};
pub use snapshot::{
  App, AppState, CacheType, DiskUse, Gpu, Interface, Latency, Memory, Process, Snapshot, Tasks, Volume,
};
pub use target::{AddressError, SourceType, Target};
pub use temperature::Temperature;
pub use token::{Token, TokenError, fingerprint};
pub use watching::{
  CallFailure, ChangeId, ChangeResult, Delivery, DestinationHealth, Fate, Instruction, Lost, OldPlace, Ping, Pings,
  PlaceId, Saved, TestAnswer, TestResult, TestState, Unusable, WatchedHealth, WatcherId, WatcherReport, Watching,
};

pub const AGENT_PORT: u16 = 7332;
/// How far ahead of the clock of this computer the time of a reading may be, in milliseconds. Two clocks run apart a
/// little in a long time.
pub const FARTHEST_AHEAD: i64 = 300_000;

pub fn now() -> i64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map_or(0, |elapsed| elapsed.as_millis() as i64)
}
