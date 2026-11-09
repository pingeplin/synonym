//! Local snapshot, change journal and `change_id` diffing for the File Provider (spec 2611.0005).

mod anchor;
mod error;
mod poll;
mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod visible;

pub use anchor::Anchor;
pub use error::SyncError;
pub use poll::{Discrepancy, DiscrepancyKind, PollReport, Poller, ReconcileReport};
pub use store::{Changes, LocalMutation, ROOT_CONTAINER, StoreConfig, SyncStore};
pub use visible::ItemVersion;
