use std::time::SystemTime;

use rusqlite::Transaction;

use super::db::{self, DbResult};
use super::{SyncStore, time};
use crate::SyncError;

const LAST_RECONCILE_KEY: &str = "last_reconcile_at";

impl SyncStore {
    pub fn reconcile_due(&self, now: SystemTime) -> Result<bool, SyncError> {
        let Some(last) = self.read(|tx| db::meta(tx, LAST_RECONCILE_KEY))? else {
            return Ok(true);
        };
        let last = time::decode(&last)?;
        Ok(match now.duration_since(last) {
            Ok(elapsed) => elapsed >= self.config.reconcile_interval,
            Err(_) => true,
        })
    }

    pub(crate) fn set_last_reconcile(tx: &Transaction<'_>, now: SystemTime) -> DbResult<()> {
        db::set_meta(tx, LAST_RECONCILE_KEY, &time::encode(now))
    }
}
