pub(crate) mod db;
mod schema;
mod time;
mod upload;

use std::collections::HashSet;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use drive_model::{FileId, Item};
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::{Anchor, ItemVersion, SyncError};
use db::{DbResult, Row};

pub const ROOT_CONTAINER: &str = "__root__";

const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);
const STORE_ID_KEY: &str = "store_id";
const LAST_RECONCILE_KEY: &str = "last_reconcile_at";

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
        let store_id = db::meta(&conn, STORE_ID_KEY)?
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| SyncError::Corrupt("store_id is missing".into()))?;
        Ok(SyncStore { conn: Mutex::new(conn), config, store_id })
    }

    pub fn schema_version(&self) -> Result<u32, SyncError> {
        self.read(|tx| schema::stored_version(tx))
    }

    pub fn current_anchor(&self) -> Result<Anchor, SyncError> {
        self.read(|tx| Ok(Anchor { store_id: self.store_id, seq: db::max_seq(tx)? }))
    }

    pub fn changes_since(&self, anchor: Anchor) -> Result<Changes, SyncError> {
        if anchor.store_id != self.store_id {
            return Err(SyncError::AnchorExpired);
        }
        self.read(|tx| {
            let current = Anchor { store_id: self.store_id, seq: db::max_seq(tx)? };
            if anchor.seq == current.seq {
                return Ok(Changes { updated: Vec::new(), deleted: Vec::new(), next: anchor });
            }
            if anchor.seq > current.seq {
                return Err(SyncError::InvalidAnchor);
            }
            let oldest = db::min_seq(tx)?.unwrap_or(0);
            if anchor.seq + 1 < oldest {
                return Err(SyncError::AnchorExpired);
            }
            let mut changes = Changes { updated: Vec::new(), deleted: Vec::new(), next: current };
            for id in db::journal_ids_after(tx, anchor.seq)? {
                match db::row(tx, &id)? {
                    Some(row) => changes.updated.push(row.item),
                    None => changes.deleted.push(id),
                }
            }
            Ok(changes)
        })
    }

    pub fn record_enumeration(&self, folder: &FileId, children: &[Item]) -> Result<(), SyncError> {
        self.write(|tx| {
            let parent = db::row(tx, folder)?.ok_or_else(|| SyncError::UnknownFolder(folder.clone()))?;
            for child in children {
                upsert_outside_poll(tx, child, &parent.view_id)?;
            }
            let listed: HashSet<&FileId> = children.iter().map(|c| &c.file_id).collect();
            for stale in db::children(tx, folder)?.into_iter().filter(|c| !listed.contains(&c.item.file_id)) {
                db::delete_subtree(tx, &stale.item.file_id)?;
            }
            db::set_enumerated(tx, folder)?;
            db::set_needs_relist(tx, folder, true)
        })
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

    /// Records the result of our own change. Writes no journal row; marks the old and new parents
    /// for one forced re-list, because `m` may be older than what a poll already stored.
    pub fn apply_local_mutation(&self, m: LocalMutation) -> Result<(), SyncError> {
        self.write(|tx| {
            let (id, new_parent) = match &m {
                LocalMutation::Upserted(item) => (&item.file_id, Some(&item.parent_id)),
                LocalMutation::Deleted(id) => (id, None),
            };
            let old_parent = db::row(tx, id)?.map(|r| r.item.parent_id);
            let target = match new_parent {
                Some(parent) => db::row(tx, parent)?.filter(|p| p.enumerated),
                None => None,
            };
            match (&m, &target) {
                (LocalMutation::Upserted(item), Some(parent)) => upsert_outside_poll(tx, item, &parent.view_id)?,
                _ => {
                    db::delete_subtree(tx, id)?;
                }
            }
            for parent in old_parent.iter().chain(new_parent) {
                db::set_needs_relist(tx, parent, true)?;
            }
            Ok(())
        })
    }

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

/// An upsert from the extension. When it moves an enumerated folder's `change_id` past the one its
/// stored children were listed under, polling would no longer descend into it; mark it for one re-list.
fn upsert_outside_poll(tx: &Transaction<'_>, item: &Item, view_id: &FileId) -> DbResult<()> {
    let relist = db::row(tx, &item.file_id)?.is_some_and(|r| r.enumerated && r.item.change_id != item.change_id);
    db::upsert(tx, item, view_id)?;
    if relist {
        db::set_needs_relist(tx, &item.file_id, true)?;
    }
    Ok(())
}
