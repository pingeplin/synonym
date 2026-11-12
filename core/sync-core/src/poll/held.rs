//! The rule for deletes held back while another view failed.

use std::collections::{HashMap, HashSet};

use drive_model::{DriveError, DriveRead, FileId};
use rusqlite::Transaction;

use super::Pass;
use super::counted::Counted;
use super::walk::ViewPass;
use crate::SyncError;
use crate::store::db;

/// A delete held because another view failed is held by at most this many consecutive passes;
/// the next pass writes it (owner decision, spec 2611.0005 step 7).
const MAX_HELD_PASSES: u32 = 3;

impl Pass {
    /// When a view failed, a delete elsewhere may be the other half of a move into that view.
    /// Such deletes are written only when the item is confirmed gone; the rest wait for the next pass.
    pub(super) async fn held_deletes<D: DriveRead>(&self, api: &Counted<'_, D>) -> HashSet<FileId> {
        let mut held = HashSet::new();
        if self.failed.is_empty() {
            return held;
        }
        let upserted: HashSet<&FileId> = self.views.iter().flat_map(|p| &p.upserts).map(|u| &u.item.file_id).collect();
        let candidates = self.views.iter().flat_map(|p| &p.deletes).filter(|d| d.origin.is_some());
        for delete in candidates.filter(|d| !upserted.contains(&d.id)) {
            if !matches!(api.get(&delete.id).await, Err(DriveError::NotFound)) {
                held.insert(delete.id.clone());
            }
        }
        held
    }
}

/// The ids of `held` that may still be held, after counting this pass. Every other count is cleared,
/// so a count only grows over consecutive passes.
pub(super) fn still_held<'p>(
    tx: &Transaction<'_>,
    passes: &'p [ViewPass],
    fresh: &[bool],
    held: &HashSet<FileId>,
) -> Result<HashSet<&'p FileId>, SyncError> {
    let counts = db::held_counts(tx)?;
    let holding: HashMap<&FileId, u32> = passes
        .iter()
        .zip(fresh)
        .filter(|(_, ok)| **ok)
        .flat_map(|(p, _)| &p.deletes)
        .map(|d| &d.id)
        .filter(|id| held.contains(*id))
        .map(|id| (id, counts.get(id).copied().unwrap_or(0)))
        .filter(|(_, n)| *n < MAX_HELD_PASSES)
        .collect();
    db::replace_held_counts(tx, holding.iter().map(|(id, n)| (*id, n + 1)))?;
    Ok(holding.into_keys().collect())
}
