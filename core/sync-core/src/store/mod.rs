pub(crate) mod db;
mod journal;
mod local;
mod reconcile;
mod schema;
mod time;
mod upload;

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use drive_model::{FileId, Item};
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::{Anchor, ItemVersion, SyncError};
use db::{DbResult, Row};

pub const ROOT_CONTAINER: &str = "__root__";

const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreConfig {
    pub journal_retention: NonZeroU32,
    pub reconcile_interval: Duration,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            journal_retention: NonZeroU32::new(10_000).expect("non-zero"),
            reconcile_interval: Duration::from_secs(6 * 60 * 60),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub updated: Vec<Item>,
    pub deleted: Vec<FileId>,
    pub next: Anchor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalMutation {
    Upserted(Item),
    Deleted(FileId),
}

/// The local snapshot and change journal in one SQLite file, shared by several processes.
pub struct SyncStore {
    conn: Mutex<Connection>,
    config: StoreConfig,
    store_id: u64,
}

impl SyncStore {
    pub fn open(path: &Path, config: StoreConfig) -> Result<SyncStore, SyncError> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        schema::too_new(schema::stored_version(&conn)?)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(SyncError::Db(format!("journal_mode is {mode}, not wal")));
        }
        schema::create_or_migrate(&mut conn)?;
        let store_id = db::meta(&conn, schema::STORE_ID_KEY)?
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| SyncError::Corrupt("store_id is missing".into()))?;
        Ok(SyncStore { conn: Mutex::new(conn), config, store_id })
    }

    pub fn schema_version(&self) -> Result<u32, SyncError> {
        self.read(|tx| schema::stored_version(tx))
    }

    pub fn item(&self, id: &FileId) -> Result<Option<(Item, ItemVersion)>, SyncError> {
        self.read(|tx| {
            Ok(db::row(tx, id)?.map(|row| {
                let version = ItemVersion::of(&row.item);
                (row.item, version)
            }))
        })
    }

    /// `None` when the folder has never been enumerated. The domain root lists every view root.
    pub fn children(&self, folder: &FileId) -> Result<Option<Vec<Item>>, SyncError> {
        self.read(|tx| {
            if !is_enumerated(tx, folder)? {
                return Ok(None);
            }
            Ok(Some(db::children(tx, folder)?.into_iter().map(|r| r.item).collect()))
        })
    }

    /// Whether `children(folder)` is `Some`, without reading the children.
    pub fn is_enumerated(&self, folder: &FileId) -> Result<bool, SyncError> {
        self.read(|tx| is_enumerated(tx, folder))
    }

    pub(crate) fn journal_retention(&self) -> u32 {
        self.config.journal_retention.get()
    }

    /// A deferred transaction: one consistent snapshot for several reads.
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Transaction<'_>) -> DbResult<T>) -> DbResult<T> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// A `BEGIN IMMEDIATE` transaction; rolled back when `f` fails.
    pub(crate) fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> DbResult<T>) -> DbResult<T> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub(crate) fn row(&self, id: &FileId) -> DbResult<Option<Row>> {
        self.read(|tx| db::row(tx, id))
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn is_enumerated(tx: &Transaction<'_>, folder: &FileId) -> DbResult<bool> {
    Ok(folder.as_str() == ROOT_CONTAINER || db::row(tx, folder)?.is_some_and(|r| r.enumerated))
}
