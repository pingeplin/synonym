use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::SyncError;

pub(crate) const SCHEMA_VERSION: u32 = 1;
pub(super) const STORE_ID_KEY: &str = "store_id";

const CREATE_V1: &str = "
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE item(
    file_id TEXT PRIMARY KEY,
    parent_id TEXT NOT NULL,
    view_id TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('file','folder')),
    size INTEGER NOT NULL,
    hash TEXT NOT NULL,
    modified_time INTEGER NOT NULL,
    change_id INTEGER NOT NULL,
    capabilities INTEGER NOT NULL,
    enumerated INTEGER NOT NULL,
    needs_relist INTEGER NOT NULL
);
CREATE INDEX item_parent ON item(parent_id);
CREATE INDEX item_view ON item(view_id);
CREATE TABLE view(view_id TEXT PRIMARY KEY, root_file_id TEXT NOT NULL, name TEXT NOT NULL, last_change_id INTEGER NOT NULL);
CREATE TABLE journal(seq INTEGER PRIMARY KEY AUTOINCREMENT, file_id TEXT NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('upsert','delete')));
CREATE TABLE held_delete(file_id TEXT PRIMARY KEY, passes INTEGER NOT NULL);
CREATE TABLE upload(
    parent TEXT NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_time INTEGER NOT NULL,
    tmp_id TEXT NOT NULL,
    PRIMARY KEY(parent, name, size, modified_time)
);
";

/// `MIGRATIONS[i]` upgrades version `i + 1` to `i + 2`.
const MIGRATIONS: [&str; SCHEMA_VERSION as usize - 1] = [];

/// 0 when the file has no schema yet.
pub(crate) fn stored_version(conn: &Connection) -> Result<u32, SyncError> {
    let has_meta: bool =
        conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')", [], |r| {
            r.get(0)
        })?;
    if !has_meta {
        return Ok(0);
    }
    let value: Option<String> =
        conn.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| r.get(0)).optional()?;
    match value {
        None => Ok(0),
        Some(v) => v.parse().map_err(|_| SyncError::Corrupt(format!("schema_version is not a number: {v}"))),
    }
}

pub(crate) fn too_new(found: u32) -> Result<(), SyncError> {
    if found > SCHEMA_VERSION { Err(SyncError::SchemaTooNew { found, supported: SCHEMA_VERSION }) } else { Ok(()) }
}

/// Creates or upgrades the schema in one `BEGIN IMMEDIATE` transaction, so concurrent openers
/// create it once and agree on one `store_id`.
pub(crate) fn create_or_migrate(conn: &mut Connection) -> Result<(), SyncError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found = stored_version(&tx)?;
    too_new(found)?;
    if found == 0 {
        tx.execute_batch(CREATE_V1)?;
        let store_id: u64 = rand::random();
        tx.execute("INSERT INTO meta(key, value) VALUES (?1, ?2)", [STORE_ID_KEY, &store_id.to_string()])?;
    } else {
        for sql in &MIGRATIONS[found as usize - 1..] {
            tx.execute_batch(sql)?;
        }
    }
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [SCHEMA_VERSION.to_string()],
    )?;
    tx.commit()?;
    Ok(())
}
