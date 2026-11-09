mod apply;
mod counted;
mod walk;

use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use drive_model::{DriveError, DriveRead, FileId};

use crate::store::db;
use crate::{SyncError, SyncStore};
use counted::Counted;
use walk::{Mode, ViewPass, Walker};

const RECONCILE_LOG: &str = "sync_core::reconcile";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollReport {
    pub requests: u32,
    pub journal_added: u32,
    pub views_added: u32,
    pub views_removed: u32,
    pub failed_views: Vec<FileId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discrepancy {
    pub folder: FileId,
    pub file_id: FileId,
    pub kind: DiscrepancyKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscrepancyKind {
    /// On the NAS, not in the store.
    Missing,
    /// In the store, not on the NAS.
    Unexpected,
    /// In both, with different visible fields.
    Changed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub requests: u32,
    pub discrepancies: Vec<Discrepancy>,
}

#[cfg(any(test, feature = "testing"))]
type WriteHook = Box<dyn FnOnce() + Send>;

/// Finds remote changes with `change_id` and writes them to the store's journal.
pub struct Poller<D> {
    store: SyncStore,
    api: D,
    #[cfg(any(test, feature = "testing"))]
    before_write: std::sync::Mutex<Option<WriteHook>>,
}

/// Result of reading every view: what to write and which views failed.
struct Pass {
    views: Vec<ViewPass>,
    failed: Vec<(FileId, DriveError)>,
}

impl<D: DriveRead> Poller<D> {
    pub fn new(store: SyncStore, api: D) -> Self {
        Self {
            store,
            api,
            #[cfg(any(test, feature = "testing"))]
            before_write: std::sync::Mutex::new(None),
        }
    }

    /// Test hook: runs once, after the next poll or reconcile has read everything and before it writes.
    #[cfg(any(test, feature = "testing"))]
    pub fn before_next_write(&self, hook: impl FnOnce() + Send + 'static) {
        *self.before_write.lock().unwrap() = Some(Box::new(hook));
    }

    pub async fn poll_once(&self) -> Result<PollReport, SyncError> {
        let api = Counted::new(&self.api);
        let walker = Walker { api: &api, store: &self.store };
        let remote = api.list_views().await?;
        let mut stored: HashMap<FileId, db::ViewRow> =
            self.store.read(|tx| db::views(tx))?.into_iter().map(|v| (v.view_id.clone(), v)).collect();

        let mut pass = Pass { views: Vec::new(), failed: Vec::new() };
        for view in &remote {
            let walked = match stored.remove(&view.root) {
                Some(row) => walker.changed(view, row).await,
                None => walker.added(view).await,
            };
            pass.record(&view.root, walked)?;
        }
        let mut gone: Vec<db::ViewRow> = stored.into_values().collect();
        gone.sort_by(|a, b| a.view_id.cmp(&b.view_id));
        pass.views.extend(gone.into_iter().map(ViewPass::removed));

        let held = pass.held_deletes(&api).await;
        self.run_write_hook();
        let applied = apply::apply(&self.store, &pass.views, &held, Mode::Poll, None)?;
        log_skipped(&applied.skipped_views);
        Ok(PollReport {
            requests: api.requests(),
            journal_added: applied.journal_added,
            views_added: applied.views_added,
            views_removed: applied.views_removed,
            failed_views: pass.failed.into_iter().map(|(id, _)| id).collect(),
        })
    }

    /// Lists every enumerated folder and writes what the polls missed. `now` is stored as the
    /// reconcile time only when every view succeeded.
    pub async fn reconcile(&self, now: SystemTime) -> Result<ReconcileReport, SyncError> {
        let api = Counted::new(&self.api);
        let walker = Walker { api: &api, store: &self.store };
        let mut pass = Pass { views: Vec::new(), failed: Vec::new() };
        for view in self.store.read(|tx| db::views(tx))? {
            let walked = walker.everything(&view).await;
            pass.record(&view.view_id, walked)?;
        }

        let held = pass.held_deletes(&api).await;
        self.run_write_hook();
        let reconciled_at = pass.failed.is_empty().then_some(now);
        let applied = apply::apply(&self.store, &pass.views, &held, Mode::Reconcile, reconciled_at)?;
        log_skipped(&applied.skipped_views);
        for d in &applied.discrepancies {
            tracing::warn!(target: RECONCILE_LOG, folder = %d.folder, file_id = %d.file_id, kind = ?d.kind,
                "change_id polling missed a change");
        }
        if let Some((_, error)) = pass.failed.into_iter().next() {
            return Err(SyncError::Drive(error));
        }
        Ok(ReconcileReport { requests: api.requests(), discrepancies: applied.discrepancies })
    }

    #[cfg(any(test, feature = "testing"))]
    fn run_write_hook(&self) {
        if let Some(hook) = self.before_write.lock().unwrap().take() {
            hook();
        }
    }

    #[cfg(not(any(test, feature = "testing")))]
    fn run_write_hook(&self) {}
}

impl Pass {
    /// A NAS error fails only this view; any other error fails the whole call.
    fn record(&mut self, view: &FileId, walked: Result<ViewPass, SyncError>) -> Result<(), SyncError> {
        match walked {
            Ok(pass) => self.views.push(pass),
            Err(SyncError::Drive(error)) => {
                tracing::warn!(view = %view, %error, "view skipped until the next poll");
                self.failed.push((view.clone(), error));
            }
            Err(other) => return Err(other),
        }
        Ok(())
    }

    /// When a view failed, a delete elsewhere may be the other half of a move into that view.
    /// Such deletes are written only when the item is confirmed gone; the rest wait for the next pass.
    async fn held_deletes<D: DriveRead>(&self, api: &Counted<'_, D>) -> HashSet<FileId> {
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

fn log_skipped(views: &[FileId]) {
    for view in views {
        tracing::info!(view = %view, "store changed during the pass; view retried next time");
    }
}
