use std::path::PathBuf;

use crate::{DriveError, FileId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadRequest {
    pub local_path: PathBuf,
    pub parent: FileId,
    pub name: String,
    /// Unix seconds.
    pub modified_time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UploadKey {
    pub parent: FileId,
    pub name: String,
    pub size: u64,
    pub modified_time: i64,
}

pub trait Progress: Send + Sync {
    /// Called at least once per MiB sent or received, and once on completion.
    fn update(&self, done: u64, total: u64);
    fn is_cancelled(&self) -> bool;
}

/// Persists the `tmp_id` of each unfinished upload. An error makes `upload` return
/// `DriveError::Journal` before it sends another data request.
pub trait UploadJournal: Send + Sync {
    fn load(&self, key: &UploadKey) -> Result<Option<String>, DriveError>;
    fn save(&self, key: &UploadKey, tmp_id: &str) -> Result<(), DriveError>;
    fn remove(&self, key: &UploadKey) -> Result<(), DriveError>;
}
