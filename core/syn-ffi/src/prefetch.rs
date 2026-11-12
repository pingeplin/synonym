//! Lists the next level of folders in the background and keeps the results in memory only
//! (spec 2611.0006, "預先讀取下一層"). Nothing here reads or writes the store: `Core` gives
//! every store value in, so a background task never blocks its runtime thread on SQLite.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use drive_model::{DriveRead, FileId, Item, ItemKind};
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, watch};
use tokio::time::Instant;

use crate::error::drive_error_name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrefetchConfig {
    /// Child folders listed ahead after one `enumerate`, in name order. 0 turns prefetch off.
    pub limit: usize,
    /// Background `list` calls at one time, for the whole `Core`.
    pub concurrency: usize,
    pub ttl: Duration,
    /// Folders whose result is kept; the oldest result leaves first.
    pub max_entries: usize,
    /// A result with more children than this is not kept.
    pub max_items: usize,
}

impl Default for PrefetchConfig {
    fn default() -> Self {
        PrefetchConfig { limit: 32, concurrency: 2, ttl: Duration::from_secs(300), max_entries: 128, max_items: 2_000 }
    }
}

/// Where a background `list` finds the session that exists now. Prefetch never logs in.
pub(crate) trait Sessions<D>: Send + Sync {
    fn current(&self) -> Option<Arc<D>>;
}

struct Listing {
    items: Vec<Item>,
    /// The folder's `change_id` in the store before its `list` started.
    change_id: u64,
    listed_at: Instant,
}

impl Listing {
    fn is_usable(&self, change_id: u64, ttl: Duration) -> bool {
        self.change_id == change_id && self.listed_at.elapsed() <= ttl
    }
}

#[derive(Default)]
struct State {
    /// Changes when the results are cleared; a `list` scheduled before that is not kept.
    generation: u64,
    listings: HashMap<FileId, Listing>,
    scheduled: HashSet<FileId>,
}

impl State {
    /// Whether a usable result of `folder` is in memory. A result that is not usable leaves it.
    fn has_usable_listing(&mut self, folder: &Item, ttl: Duration) -> bool {
        let usable = self.listings.get(&folder.file_id).is_some_and(|l| l.is_usable(folder.change_id, ttl));
        if !usable {
            self.listings.remove(&folder.file_id);
        }
        usable
    }
}

struct Shared {
    config: PrefetchConfig,
    state: Mutex<State>,
    scheduled_count: watch::Sender<usize>,
    /// Marked changed by `Prefetcher::stop`: every task scheduled before that ends.
    stops: watch::Sender<()>,
    permits: Semaphore,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn keep(&self, scheduled: &Scheduled, items: Vec<Item>) {
        let limits = &self.config;
        let mut state = self.state();
        if state.generation != scheduled.generation || items.len() > limits.max_items || limits.max_entries == 0 {
            return;
        }
        state.listings.remove(&scheduled.folder);
        while state.listings.len() >= limits.max_entries {
            let Some(oldest) = state.listings.iter().min_by_key(|(_, l)| l.listed_at).map(|(id, _)| id.clone()) else {
                break;
            };
            state.listings.remove(&oldest);
        }
        let listing = Listing { items, change_id: scheduled.change_id, listed_at: Instant::now() };
        state.listings.insert(scheduled.folder.clone(), listing);
    }
}

/// One scheduled folder. Dropping it, when its task ends or is dropped before it ever ran,
/// lets the folder be scheduled again and wakes `Prefetcher::idle`.
struct Scheduled {
    shared: Arc<Shared>,
    folder: FileId,
    change_id: u64,
    generation: u64,
}

impl Scheduled {
    async fn list_ahead<D: DriveRead>(&self, sessions: Arc<dyn Sessions<D>>) {
        let shared = &self.shared;
        // The semaphore is never closed, so this always holds a permit until the `list` ends.
        let _permit = shared.permits.acquire().await;
        if shared.state().generation != self.generation {
            return;
        }
        let Some(client) = sessions.current() else {
            return;
        };
        match client.list(&self.folder).await {
            Ok(items) => shared.keep(self, items),
            Err(e) => tracing::debug!(error = drive_error_name(&e), "prefetch list failed"),
        }
    }
}

impl Drop for Scheduled {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.scheduled.remove(&self.folder);
        self.shared.scheduled_count.send_replace(state.scheduled.len());
    }
}

/// `scheduled` is the first parameter so that it is dropped last: the result is in memory, or the
/// `list` future and its session handle are gone, before the folder stops counting as scheduled.
async fn run<D: DriveRead>(scheduled: Scheduled, sessions: Arc<dyn Sessions<D>>, mut stopped: watch::Receiver<()>) {
    tokio::select! {
        biased;
        _ = stopped.changed() => {}
        () = scheduled.list_ahead(sessions) => {}
    }
}

pub(crate) struct Prefetcher<D> {
    sessions: Arc<dyn Sessions<D>>,
    shared: Arc<Shared>,
}

impl<D: DriveRead + 'static> Prefetcher<D> {
    pub(crate) fn new(config: PrefetchConfig, sessions: Arc<dyn Sessions<D>>) -> Self {
        let permits = Semaphore::new(config.concurrency.max(1));
        let shared = Shared {
            config,
            state: Mutex::default(),
            scheduled_count: watch::Sender::new(0),
            stops: watch::Sender::new(()),
            permits,
        };
        Prefetcher { sessions, shared: Arc::new(shared) }
    }

    /// Starts a background `list` for the first `limit` folders of `children` in name order,
    /// except those `is_listed` reports, those with a usable result and those already scheduled.
    /// A `list` that finds no session when its turn comes does nothing.
    pub(crate) fn schedule(&self, children: &[Item], is_listed: impl Fn(&FileId) -> bool) {
        let Ok(runtime) = Handle::try_current() else {
            return;
        };
        let config = &self.shared.config;
        let mut folders: Vec<&Item> = children.iter().filter(|c| c.kind == ItemKind::Folder).collect();
        folders.sort_by_cached_key(|f| (f.name.to_lowercase(), f.file_id.clone()));
        folders.truncate(config.limit);
        folders.retain(|f| !is_listed(&f.file_id));

        let mut tasks = Vec::new();
        let mut state = self.shared.state();
        for folder in folders {
            let id = &folder.file_id;
            if !state.has_usable_listing(folder, config.ttl) && state.scheduled.insert(id.clone()) {
                let scheduled = Scheduled {
                    shared: self.shared.clone(),
                    folder: id.clone(),
                    change_id: folder.change_id,
                    generation: state.generation,
                };
                tasks.push(run(scheduled, self.sessions.clone(), self.shared.stops.subscribe()));
            }
        }
        self.shared.scheduled_count.send_replace(state.scheduled.len());
        drop(state);
        // Spawned without the lock: a runtime that is shutting down drops a task at once, and
        // dropping a `Scheduled` takes the lock.
        for task in tasks {
            runtime.spawn(task);
        }
    }

    /// The kept children of `folder` when they are still usable. `change_id` is what the store
    /// has for `folder` now; `None` when its row is gone. The result leaves memory either way.
    pub(crate) fn take(&self, folder: &FileId, change_id: Option<u64>) -> Option<Vec<Item>> {
        let listing = self.shared.state().listings.remove(folder)?;
        change_id.is_some_and(|c| listing.is_usable(c, self.shared.config.ttl)).then_some(listing.items)
    }

    /// Drops every result, also the results of the `list` calls that are scheduled or running.
    pub(crate) fn clear(&self) {
        let mut state = self.shared.state();
        state.generation += 1;
        state.listings.clear();
    }

    /// `clear`, and every scheduled or running `list` has ended when this returns.
    pub(crate) async fn stop(&self) {
        self.clear();
        self.shared.stops.send_replace(());
        self.idle().await;
    }

    /// Returns when no `list` is scheduled or running.
    pub(crate) async fn idle(&self) {
        let mut scheduled = self.shared.scheduled_count.subscribe();
        let _ = scheduled.wait_for(|count| *count == 0).await;
    }
}
