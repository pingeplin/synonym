use std::collections::HashSet;

use drive_model::{FileId, Item};
use rusqlite::Transaction;

use super::db::{self, DbResult};
use super::{LocalMutation, SyncStore};
use crate::SyncError;

impl SyncStore {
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
