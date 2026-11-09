use drive_model::{DriveError, FileId};
use rusqlite::ErrorCode;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SyncError {
    #[error("sync anchor expired")]
    AnchorExpired,
    #[error("invalid sync anchor")]
    InvalidAnchor,
    #[error("folder {0} is not in the store")]
    UnknownFolder(FileId),
    #[error("database schema version {found} is newer than the supported version {supported}")]
    SchemaTooNew { found: u32, supported: u32 },
    #[error("corrupt database: {0}")]
    Corrupt(String),
    #[error("drive error: {0}")]
    Drive(DriveError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DriveError> for SyncError {
    fn from(e: DriveError) -> Self {
        SyncError::Drive(e)
    }
}

impl From<rusqlite::Error> for SyncError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => SyncError::Corrupt(e.to_string()),
            _ => SyncError::Db(e.to_string()),
        }
    }
}
