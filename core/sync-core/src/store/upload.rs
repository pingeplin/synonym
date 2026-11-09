use drive_model::{DriveError, UploadJournal, UploadKey};
use rusqlite::{OptionalExtension, params};

use super::SyncStore;
use crate::SyncError;

fn journal_error(e: SyncError) -> DriveError {
    DriveError::Journal(e.to_string())
}

impl UploadJournal for SyncStore {
    fn load(&self, key: &UploadKey) -> Result<Option<String>, DriveError> {
        self.read(|tx| {
            Ok(tx
                .prepare_cached(
                    "SELECT tmp_id FROM upload WHERE parent = ?1 AND name = ?2 AND size = ?3 AND modified_time = ?4",
                )?
                .query_row(params![key.parent.as_str(), key.name, key.size as i64, key.modified_time], |r| r.get(0))
                .optional()?)
        })
        .map_err(journal_error)
    }

    fn save(&self, key: &UploadKey, tmp_id: &str) -> Result<(), DriveError> {
        self.write(|tx| {
            tx.prepare_cached(
                "INSERT INTO upload(parent, name, size, modified_time, tmp_id) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(parent, name, size, modified_time) DO UPDATE SET tmp_id = excluded.tmp_id",
            )?
            .execute(params![
                key.parent.as_str(),
                key.name,
                key.size as i64,
                key.modified_time,
                tmp_id
            ])?;
            Ok(())
        })
        .map_err(journal_error)
    }

    fn remove(&self, key: &UploadKey) -> Result<(), DriveError> {
        self.write(|tx| {
            tx.prepare_cached(
                "DELETE FROM upload WHERE parent = ?1 AND name = ?2 AND size = ?3 AND modified_time = ?4",
            )?
            .execute(params![key.parent.as_str(), key.name, key.size as i64, key.modified_time])?;
            Ok(())
        })
        .map_err(journal_error)
    }
}
