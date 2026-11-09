//! The write phase: merges every view's changes and writes them in one transaction.

use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use drive_model::FileId;
use rusqlite::Transaction;

use super::walk::{Mode, ViewChange, ViewPass};
use super::{Discrepancy, DiscrepancyKind};
use crate::store::db::{self, JournalKind, ViewRow};
use crate::{SyncError, SyncStore};

#[derive(Debug, Default)]
pub(super) struct Applied {
    pub journal_added: u32,
    pub views_added: u32,
    pub views_removed: u32,
    pub discrepancies: Vec<Discrepancy>,
    pub skipped_views: Vec<FileId>,
}

/// A delete held because another view failed is held by at most this many consecutive passes;
/// the next pass writes it (owner decision, spec 2611.0005 step 7).
const MAX_HELD_PASSES: u32 = 3;

/// What may be written, after the optimistic check and the cross-view merge.
struct Plan<'p> {
    written: Vec<&'p ViewPass>,
    /// Upserts that are written; a delete of the same id is merged into them.
    upserted: HashSet<&'p FileId>,
    /// Deletes of these ids are not written.
    withheld: HashSet<&'p FileId>,
}

impl<'p> Plan<'p> {
    fn new(passes: &'p [ViewPass], fresh: &[bool], held: HashSet<&'p FileId>) -> Self {
        let mut upsert_in: HashMap<&FileId, usize> = HashMap::new();
        let mut delete_in: HashMap<&FileId, usize> = HashMap::new();
        for (i, pass) in passes.iter().enumerate() {
            upsert_in.extend(pass.upserts.iter().map(|u| (&u.item.file_id, i)));
            delete_in.extend(pass.deletes.iter().map(|d| (&d.id, i)));
        }
        let half_skipped: HashSet<&FileId> = upsert_in
            .iter()
            .filter(|(id, u)| delete_in.get(*id).is_some_and(|d| !fresh[**u] || !fresh[*d]))
            .map(|(id, _)| *id)
            .collect();
        let written: Vec<&ViewPass> = passes.iter().zip(fresh).filter(|(_, ok)| **ok).map(|(p, _)| p).collect();
        let upserted = written
            .iter()
            .flat_map(|p| &p.upserts)
            .map(|u| &u.item.file_id)
            .filter(|id| !half_skipped.contains(id))
            .collect();
        let withheld = half_skipped.into_iter().chain(held).collect();
        Plan { written, upserted, withheld }
    }
}

/// The ids of `held` that may still be held, after counting this pass. Every other count is cleared,
/// so a count only grows over consecutive passes.
fn still_held<'p>(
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

pub(super) fn apply(
    store: &SyncStore,
    passes: &[ViewPass],
    held: &HashSet<FileId>,
    mode: Mode,
    reconciled_at: Option<SystemTime>,
) -> Result<Applied, SyncError> {
    store.write(|tx| {
        let fresh = passes
            .iter()
            .map(|p| p.guards.iter().try_fold(true, |ok, g| Ok::<_, SyncError>(ok && g.holds(tx)?)))
            .collect::<Result<Vec<bool>, _>>()?;
        let held = still_held(tx, passes, &fresh, held)?;
        let plan = Plan::new(passes, &fresh, held);
        let mut out = Applied {
            skipped_views: passes.iter().zip(&fresh).filter(|(_, ok)| !**ok).map(|(p, _)| p.view.clone()).collect(),
            ..Applied::default()
        };
        for pass in &plan.written {
            write_upserts(tx, pass, &plan, mode, &mut out)?;
        }
        for pass in &plan.written {
            write_deletes(tx, pass, &plan, mode, &mut out)?;
            if mode == Mode::Poll {
                write_poll_state(tx, pass, &plan, &mut out)?;
            }
        }
        if out.journal_added > 0 {
            db::prune_journal(tx, store.journal_retention())?;
        }
        if let Some(now) = reconciled_at
            && out.skipped_views.is_empty()
        {
            SyncStore::set_last_reconcile(tx, now)?;
        }
        Ok(out)
    })
}

/// Every view's upserts are written before any delete, so an item moved out of a deleted folder
/// (in any view) is no longer below it when the folder's subtree is removed.
fn write_upserts(
    tx: &Transaction<'_>,
    pass: &ViewPass,
    plan: &Plan<'_>,
    mode: Mode,
    out: &mut Applied,
) -> Result<(), SyncError> {
    for upsert in pass.upserts.iter().filter(|u| plan.upserted.contains(&u.item.file_id)) {
        let id = &upsert.item.file_id;
        db::upsert(tx, &upsert.item, &pass.view)?;
        db::append_journal(tx, id, JournalKind::Upsert)?;
        out.journal_added += 1;
        if mode == Mode::Reconcile
            && let Some(folder) = &upsert.origin
        {
            let kind = if upsert.stored.is_some() { DiscrepancyKind::Changed } else { DiscrepancyKind::Missing };
            out.discrepancies.push(Discrepancy { folder: folder.clone(), file_id: id.clone(), kind });
        }
    }
    Ok(())
}

fn write_deletes(
    tx: &Transaction<'_>,
    pass: &ViewPass,
    plan: &Plan<'_>,
    mode: Mode,
    out: &mut Applied,
) -> Result<(), SyncError> {
    let merged_or_withheld = |id: &FileId| plan.upserted.contains(id) || plan.withheld.contains(id);
    for delete in pass.deletes.iter().filter(|d| !merged_or_withheld(&d.id)) {
        for removed in db::delete_subtree(tx, &delete.id)? {
            db::append_journal(tx, &removed, JournalKind::Delete)?;
            out.journal_added += 1;
        }
        if mode == Mode::Reconcile
            && let Some(folder) = &delete.origin
        {
            out.discrepancies.push(Discrepancy {
                folder: folder.clone(),
                file_id: delete.id.clone(),
                kind: DiscrepancyKind::Unexpected,
            });
        }
    }
    Ok(())
}

/// `change_id`s, the view row and `needs_relist`. A listed folder keeps `needs_relist` when its
/// listing was inconsistent or one of its changes was held back.
fn write_poll_state(
    tx: &Transaction<'_>,
    pass: &ViewPass,
    plan: &Plan<'_>,
    out: &mut Applied,
) -> Result<(), SyncError> {
    let held_upserts = pass.upserts.iter().filter(|u| !plan.upserted.contains(&u.item.file_id)).map(|u| &u.origin);
    let held_deletes = pass
        .deletes
        .iter()
        .filter(|d| plan.withheld.contains(&d.id) && !plan.upserted.contains(&d.id))
        .map(|d| &d.origin);
    let relist: HashSet<&FileId> = held_upserts.chain(held_deletes).flatten().collect();
    for (id, change_id) in &pass.touches {
        db::set_change_id(tx, id, *change_id)?;
    }
    match &pass.change {
        ViewChange::Added { name, last_change_id } | ViewChange::Updated { name, last_change_id } => {
            let row = ViewRow { view_id: pass.view.clone(), name: name.clone(), last_change_id: *last_change_id };
            db::put_view(tx, &row)?;
            out.views_added += u32::from(matches!(pass.change, ViewChange::Added { .. }));
        }
        ViewChange::Removed => {
            db::delete_view(tx, &pass.view)?;
            out.views_removed += 1;
        }
        ViewChange::Unchanged => {}
    }
    for (folder, consistent) in &pass.listed {
        db::set_needs_relist(tx, folder, !consistent || relist.contains(folder))?;
    }
    Ok(())
}
