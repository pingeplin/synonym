//! Row-level access to the schema. Every function runs inside the caller's transaction.

use std::collections::HashMap;

use drive_model::{FileId, Item};
use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, params};

use crate::SyncError;
use crate::visible::{capabilities_from_bytes, kind_from_tag, kind_tag};

pub(crate) type DbResult<T> = Result<T, SyncError>;

/// One `item` row. Equality covers every column, so it serves as the optimistic-lock snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub item: Item,
    pub view_id: FileId,
    pub enumerated: bool,
    pub needs_relist: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewRow {
    pub view_id: FileId,
    pub name: String,
    pub last_change_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JournalKind {
    Upsert,
    Delete,
}

const ITEM_COLUMNS: &str = "file_id, parent_id, view_id, name, kind, size, hash, modified_time, change_id, \
                            capabilities, enumerated, needs_relist";

fn read_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let kind: String = r.get(4)?;
    let kind = kind_from_tag(&kind)
        .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(4, Type::Text, format!("kind {kind:?}").into()))?;
    let capabilities: i64 = r.get(9)?;
    let item = Item {
        file_id: FileId::new(r.get::<_, String>(0)?),
        parent_id: FileId::new(r.get::<_, String>(1)?),
        name: r.get(3)?,
        kind,
        size: r.get::<_, i64>(5)? as u64,
        hash: r.get(6)?,
        modified_time: r.get(7)?,
        change_id: r.get::<_, i64>(8)? as u64,
        capabilities: capabilities_from_bytes((capabilities as u16).to_be_bytes()),
    };
    Ok(Row { item, view_id: FileId::new(r.get::<_, String>(2)?), enumerated: r.get(10)?, needs_relist: r.get(11)? })
}

fn query_rows(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> DbResult<Vec<Row>> {
    let mut stmt = conn.prepare_cached(sql)?;
    Ok(stmt.query_map(params, read_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(crate) fn row(conn: &Connection, id: &FileId) -> DbResult<Option<Row>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM item WHERE file_id = ?1");
    Ok(query_rows(conn, &sql, [id.as_str()])?.pop())
}

pub(crate) fn children(conn: &Connection, parent: &FileId) -> DbResult<Vec<Row>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM item WHERE parent_id = ?1 ORDER BY file_id");
    query_rows(conn, &sql, [parent.as_str()])
}

pub(crate) fn relist_folders(conn: &Connection, view: &FileId) -> DbResult<Vec<FileId>> {
    ids(
        conn,
        "SELECT file_id FROM item WHERE view_id = ?1 AND kind = 'folder' AND enumerated = 1 AND needs_relist = 1
         ORDER BY file_id",
        view,
    )
}

pub(crate) fn enumerated_folders(conn: &Connection, view: &FileId) -> DbResult<Vec<FileId>> {
    ids(
        conn,
        "SELECT file_id FROM item WHERE view_id = ?1 AND kind = 'folder' AND enumerated = 1 ORDER BY file_id",
        view,
    )
}

fn ids(conn: &Connection, sql: &str, param: &FileId) -> DbResult<Vec<FileId>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let ids = stmt.query_map([param.as_str()], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids.into_iter().map(FileId::new).collect())
}

/// Inserts a new row (not enumerated) or replaces the visible fields and `change_id` of an existing one.
/// `enumerated`, `needs_relist` and stored descendants are kept. Descendants follow a change of view.
pub(crate) fn upsert(conn: &Connection, item: &Item, view_id: &FileId) -> DbResult<()> {
    let previous_view: Option<String> = conn
        .query_row("SELECT view_id FROM item WHERE file_id = ?1", [item.file_id.as_str()], |r| r.get(0))
        .optional()?;
    conn.prepare_cached(
        "INSERT INTO item(file_id, parent_id, view_id, name, kind, size, hash, modified_time, change_id, capabilities,
                          enumerated, needs_relist)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0)
         ON CONFLICT(file_id) DO UPDATE SET
            parent_id = excluded.parent_id, view_id = excluded.view_id, name = excluded.name, kind = excluded.kind,
            size = excluded.size, hash = excluded.hash, modified_time = excluded.modified_time,
            change_id = excluded.change_id, capabilities = excluded.capabilities",
    )?
    .execute(params![
        item.file_id.as_str(),
        item.parent_id.as_str(),
        view_id.as_str(),
        item.name,
        kind_tag(item.kind),
        item.size as i64,
        item.hash,
        item.modified_time,
        item.change_id as i64,
        i64::from(u16::from_be_bytes(item.capabilities.to_bytes())),
    ])?;
    if previous_view.is_some_and(|v| v != view_id.as_str()) {
        conn.execute(
            "WITH RECURSIVE sub(id) AS (
                SELECT file_id FROM item WHERE parent_id = ?1
                UNION SELECT item.file_id FROM item JOIN sub ON item.parent_id = sub.id)
             UPDATE item SET view_id = ?2 WHERE file_id IN sub",
            params![item.file_id.as_str(), view_id.as_str()],
        )?;
    }
    Ok(())
}

pub(crate) fn set_change_id(conn: &Connection, id: &FileId, change_id: u64) -> DbResult<()> {
    conn.prepare_cached("UPDATE item SET change_id = ?2 WHERE file_id = ?1")?
        .execute(params![id.as_str(), change_id as i64])?;
    Ok(())
}

pub(crate) fn set_enumerated(conn: &Connection, id: &FileId) -> DbResult<()> {
    conn.prepare_cached("UPDATE item SET enumerated = 1 WHERE file_id = ?1")?.execute([id.as_str()])?;
    Ok(())
}

pub(crate) fn set_needs_relist(conn: &Connection, id: &FileId, value: bool) -> DbResult<()> {
    conn.prepare_cached("UPDATE item SET needs_relist = ?2 WHERE file_id = ?1")?
        .execute(params![id.as_str(), value])?;
    Ok(())
}

/// Removes `root` and its stored descendants, following the current `parent_id` links; write moves
/// first, so moved items are no longer below `root`. Returns the removed ids, parents before children.
pub(crate) fn delete_subtree(conn: &Connection, root: &FileId) -> DbResult<Vec<FileId>> {
    let mut removed = Vec::new();
    let mut pending = vec![root.clone()];
    while let Some(id) = pending.pop() {
        let deleted = conn.prepare_cached("DELETE FROM item WHERE file_id = ?1")?.execute([id.as_str()])?;
        if deleted == 0 {
            continue;
        }
        pending.extend(children(conn, &id)?.into_iter().map(|c| c.item.file_id));
        removed.push(id);
    }
    Ok(removed)
}

pub(crate) fn view_row(conn: &Connection, id: &FileId) -> DbResult<Option<ViewRow>> {
    Ok(conn
        .prepare_cached("SELECT view_id, name, last_change_id FROM view WHERE view_id = ?1")?
        .query_row([id.as_str()], read_view)
        .optional()?)
}

pub(crate) fn views(conn: &Connection) -> DbResult<Vec<ViewRow>> {
    let mut stmt = conn.prepare_cached("SELECT view_id, name, last_change_id FROM view ORDER BY view_id")?;
    Ok(stmt.query_map([], read_view)?.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<ViewRow> {
    Ok(ViewRow {
        view_id: FileId::new(r.get::<_, String>(0)?),
        name: r.get(1)?,
        last_change_id: r.get::<_, i64>(2)? as u64,
    })
}

pub(crate) fn put_view(conn: &Connection, view: &ViewRow) -> DbResult<()> {
    conn.prepare_cached(
        "INSERT INTO view(view_id, root_file_id, name, last_change_id) VALUES (?1, ?1, ?2, ?3)
         ON CONFLICT(view_id) DO UPDATE SET name = excluded.name, last_change_id = excluded.last_change_id",
    )?
    .execute(params![view.view_id.as_str(), view.name, view.last_change_id as i64])?;
    Ok(())
}

pub(crate) fn delete_view(conn: &Connection, id: &FileId) -> DbResult<()> {
    conn.prepare_cached("DELETE FROM view WHERE view_id = ?1")?.execute([id.as_str()])?;
    Ok(())
}

pub(crate) fn append_journal(conn: &Connection, id: &FileId, kind: JournalKind) -> DbResult<()> {
    let kind = match kind {
        JournalKind::Upsert => "upsert",
        JournalKind::Delete => "delete",
    };
    conn.prepare_cached("INSERT INTO journal(file_id, kind) VALUES (?1, ?2)")?.execute([id.as_str(), kind])?;
    Ok(())
}

pub(crate) fn prune_journal(conn: &Connection, retention: u32) -> DbResult<()> {
    conn.prepare_cached("DELETE FROM journal WHERE seq <= (SELECT MAX(seq) FROM journal) - ?1")?
        .execute([i64::from(retention)])?;
    Ok(())
}

/// The newest sequence number ever written. Pruning always keeps the newest row, so `MAX(seq)` is exact.
pub(crate) fn max_seq(conn: &Connection) -> DbResult<u64> {
    let seq: Option<i64> = conn.query_row("SELECT MAX(seq) FROM journal", [], |r| r.get(0))?;
    Ok(seq.unwrap_or(0) as u64)
}

pub(crate) fn min_seq(conn: &Connection) -> DbResult<Option<u64>> {
    let seq: Option<i64> = conn.query_row("SELECT MIN(seq) FROM journal", [], |r| r.get(0))?;
    Ok(seq.map(|s| s as u64))
}

/// Distinct file ids with a journal row after `seq`, ordered by their newest row.
pub(crate) fn journal_ids_after(conn: &Connection, seq: u64) -> DbResult<Vec<FileId>> {
    let mut stmt =
        conn.prepare_cached("SELECT file_id FROM journal WHERE seq > ?1 GROUP BY file_id ORDER BY MAX(seq)")?;
    let ids = stmt.query_map([seq as i64], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids.into_iter().map(FileId::new).collect())
}

/// How many consecutive passes held each delete back.
pub(crate) fn held_counts(conn: &Connection) -> DbResult<HashMap<FileId, u32>> {
    let mut stmt = conn.prepare_cached("SELECT file_id, passes FROM held_delete")?;
    let rows = stmt
        .query_map([], |r| Ok((FileId::new(r.get::<_, String>(0)?), r.get::<_, u32>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(rows)
}

pub(crate) fn replace_held_counts<'a>(
    conn: &Connection,
    counts: impl Iterator<Item = (&'a FileId, u32)>,
) -> DbResult<()> {
    conn.execute("DELETE FROM held_delete", [])?;
    let mut insert = conn.prepare_cached("INSERT INTO held_delete(file_id, passes) VALUES (?1, ?2)")?;
    for (id, passes) in counts {
        insert.execute(params![id.as_str(), passes])?;
    }
    Ok(())
}

pub(crate) fn meta(conn: &Connection, key: &str) -> DbResult<Option<String>> {
    Ok(conn.prepare_cached("SELECT value FROM meta WHERE key = ?1")?.query_row([key], |r| r.get(0)).optional()?)
}

pub(crate) fn set_meta(conn: &Connection, key: &str, value: &str) -> DbResult<()> {
    conn.prepare_cached(
        "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?
    .execute([key, value])?;
    Ok(())
}
