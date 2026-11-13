//! Types and traits shared by `syno-drive` and `sync-core` (spec 2611.0004, Interface Contract).

mod api;
mod error;
mod id;
mod item;
mod quota;
mod task;
mod upload;

pub use api::{DriveRead, DriveWrite, ExpiryDoubt};
pub use error::DriveError;
pub use id::FileId;
pub use item::{Capabilities, Item, ItemKind, View, ViewKind};
pub use quota::{DriveQuota, Quota};
pub use task::{TaskError, TaskOutcome, TaskTarget};
pub use upload::{Progress, UploadJournal, UploadKey, UploadRequest};
