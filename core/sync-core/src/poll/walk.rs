//! The read phase: reads the NAS and the store for one view and records what should change.
//! Nothing is written here.

use std::collections::{HashSet, VecDeque};

use drive_model::{DriveError, DriveRead, FileId, Item, ItemKind, View};

use super::counted::Counted;
use crate::store::db::{self, Row, ViewRow};
use crate::visible::same_visible;
use crate::{ROOT_CONTAINER, SyncError, SyncStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Poll,
    Reconcile,
}

impl Mode {
    pub fn follows_change_ids(self) -> bool {
        self == Mode::Poll
    }

    pub fn skips_inconsistent_listing(self) -> bool {
        self == Mode::Reconcile
    }

    pub fn reports_discrepancies(self) -> bool {
        self == Mode::Reconcile
    }

    pub fn writes_poll_state(self) -> bool {
        self == Mode::Poll
    }

    fn stored_item(self, row: &Row, remote: &Item) -> Item {
        match self {
            Mode::Poll => remote.clone(),
            Mode::Reconcile => Item { change_id: row.item.change_id, ..remote.clone() },
        }
    }
}

/// Store state read during the walk; the write is skipped when any of it changed since.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Guard {
    Row(FileId, Option<Row>),
    Children(FileId, Vec<Row>),
    View(FileId, Option<ViewRow>),
}

impl Guard {
    pub fn holds(&self, tx: &rusqlite::Connection) -> Result<bool, SyncError> {
        Ok(match self {
            Guard::Row(id, row) => db::row(tx, id)? == *row,
            Guard::Children(id, rows) => db::children(tx, id)? == *rows,
            Guard::View(id, row) => db::view_row(tx, id)? == *row,
        })
    }
}

#[derive(Debug)]
pub(super) struct Upsert {
    pub item: Item,
    /// The listed folder that showed the item; `None` for a view root.
    pub origin: Option<FileId>,
    pub stored: Option<Row>,
}

#[derive(Debug)]
pub(super) struct Delete {
    pub id: FileId,
    /// The listed folder that no longer shows the item; `None` when its view disappeared.
    pub origin: Option<FileId>,
}

#[derive(Debug)]
pub(super) enum ViewChange {
    Added { name: String, last_change_id: u64 },
    Removed,
    Updated { name: String, last_change_id: u64 },
    Unchanged,
}

#[derive(Debug)]
pub(super) struct ViewPass {
    pub view: FileId,
    pub change: ViewChange,
    pub guards: Vec<Guard>,
    pub upserts: Vec<Upsert>,
    pub deletes: Vec<Delete>,
    /// New `change_id` of rows whose visible fields did not change.
    pub touches: Vec<(FileId, u64)>,
    /// Listed folders and whether each listing was consistent.
    pub listed: Vec<(FileId, bool)>,
}

impl ViewPass {
    fn new(view: FileId, change: ViewChange) -> Self {
        Self {
            view,
            change,
            guards: Vec::new(),
            upserts: Vec::new(),
            deletes: Vec::new(),
            touches: Vec::new(),
            listed: Vec::new(),
        }
    }

    pub fn removed(view: ViewRow) -> Self {
        let mut pass = ViewPass::new(view.view_id.clone(), ViewChange::Removed);
        pass.deletes.push(Delete { id: view.view_id.clone(), origin: None });
        pass.guards.push(Guard::View(view.view_id.clone(), Some(view)));
        pass
    }
}

pub(super) struct Walker<'a, D> {
    pub api: &'a Counted<'a, D>,
    pub store: &'a SyncStore,
}

/// Per-view traversal state.
struct Walk {
    pass: ViewPass,
    mode: Mode,
    queue: VecDeque<(FileId, u64)>,
    listed: HashSet<FileId>,
    /// Items a listing in this walk showed; they exist on the NAS.
    seen: HashSet<FileId>,
    /// Stored items a listing in this walk no longer showed.
    missing: HashSet<FileId>,
}

impl<D: DriveRead> Walker<'_, D> {
    async fn root_item(&self, view: &View) -> Result<Item, SyncError> {
        let item = self.api.get(&view.root).await?;
        Ok(Item { parent_id: FileId::new(ROOT_CONTAINER), name: view.name.clone(), ..item })
    }

    pub async fn added(&self, view: &View) -> Result<ViewPass, SyncError> {
        let root = self.root_item(view).await?;
        let change = ViewChange::Added { name: view.name.clone(), last_change_id: root.change_id };
        let mut pass = ViewPass::new(view.root.clone(), change);
        pass.guards.push(Guard::View(view.root.clone(), None));
        let stored = self.store.row(&view.root)?;
        pass.guards.push(Guard::Row(view.root.clone(), stored.clone()));
        pass.upserts.push(Upsert { item: root, origin: None, stored });
        Ok(pass)
    }

    /// Poll steps 2–3: the root, then every enumerated folder whose `change_id` changed, then every
    /// folder marked `needs_relist`.
    pub async fn changed(&self, view: &View, stored_view: ViewRow) -> Result<ViewPass, SyncError> {
        let root = self.root_item(view).await?;
        let root_changed = root.change_id != stored_view.last_change_id;
        let change = ViewChange::Updated { name: view.name.clone(), last_change_id: root.change_id };
        let mut walk = Walk::new(ViewPass::new(view.root.clone(), change), Mode::Poll);
        walk.pass.guards.push(Guard::View(view.root.clone(), Some(stored_view)));

        let root_row = self.store.row(&view.root)?;
        walk.pass.guards.push(Guard::Row(view.root.clone(), root_row.clone()));
        match &root_row {
            Some(row) if same_visible(&row.item, &root) => {
                walk.pass.touches.push((root.file_id.clone(), root.change_id))
            }
            _ => walk.pass.upserts.push(Upsert { item: root.clone(), origin: None, stored: root_row.clone() }),
        }

        let relist = self.top_down(self.store.read(|tx| db::relist_folders(tx, &view.root))?)?;
        if root_changed && root_row.is_some_and(|r| r.enumerated) {
            walk.queue.push_back((view.root.clone(), root.change_id));
        }
        for folder in relist {
            self.drain(&mut walk).await?;
            if walk.listed.contains(&folder) {
                continue;
            }
            if let Some(before) = self.change_id_unless_gone(&walk, &folder).await? {
                walk.pass.touches.push((folder.clone(), before));
                walk.queue.push_back((folder, before));
            }
        }
        self.drain(&mut walk).await?;
        Ok(walk.pass)
    }

    /// The folder's current `change_id`, or `None` when this walk or the NAS shows it is gone.
    async fn change_id_unless_gone(&self, walk: &Walk, folder: &FileId) -> Result<Option<u64>, SyncError> {
        if self.known_gone(walk, folder)? {
            return Ok(None);
        }
        match self.api.get(folder).await {
            Ok(item) => Ok(Some(item.change_id)),
            Err(DriveError::NotFound) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// True when `id`, or a stored ancestor, was missing from a listing in this walk and was not shown
    /// by another listing since (a move). Listing such a folder would fail or resurrect a deleted subtree.
    fn known_gone(&self, walk: &Walk, id: &FileId) -> Result<bool, SyncError> {
        let mut current = id.clone();
        let mut visited = HashSet::new();
        while visited.insert(current.clone()) {
            if walk.seen.contains(&current) {
                return Ok(false);
            }
            if walk.missing.contains(&current) {
                return Ok(true);
            }
            match self.store.row(&current)? {
                Some(row) => current = row.item.parent_id,
                None => return Ok(false),
            }
        }
        Ok(false)
    }

    /// Reconcile: every enumerated folder, top-down, regardless of `change_id` and `needs_relist`.
    pub async fn everything(&self, view: &ViewRow) -> Result<ViewPass, SyncError> {
        let mut walk = Walk::new(ViewPass::new(view.view_id.clone(), ViewChange::Unchanged), Mode::Reconcile);
        let folders = self.top_down(self.store.read(|tx| db::enumerated_folders(tx, &view.view_id))?)?;
        for folder in folders {
            if let Some(before) = self.change_id_unless_gone(&walk, &folder).await? {
                walk.queue.push_back((folder, before));
                self.drain(&mut walk).await?;
            }
        }
        Ok(walk.pass)
    }

    /// Parents before children: sorted by the number of stored ancestors.
    fn top_down(&self, folders: Vec<FileId>) -> Result<Vec<FileId>, SyncError> {
        let mut ranked = self.store.read(|tx| {
            folders
                .into_iter()
                .map(|f| {
                    let mut seen = HashSet::from([f.clone()]);
                    let mut current = db::row(tx, &f)?;
                    while let Some(row) = current.filter(|r| seen.insert(r.item.parent_id.clone())) {
                        current = db::row(tx, &row.item.parent_id)?;
                    }
                    Ok((seen.len(), f))
                })
                .collect::<Result<Vec<_>, SyncError>>()
        })?;
        ranked.sort();
        Ok(ranked.into_iter().map(|(_, f)| f).collect())
    }

    async fn drain(&self, walk: &mut Walk) -> Result<(), SyncError> {
        while let Some((folder, before)) = walk.queue.pop_front() {
            if walk.listed.insert(folder.clone()) {
                self.list_folder(walk, folder, before).await?;
            }
        }
        Ok(())
    }

    async fn list_folder(&self, walk: &mut Walk, folder: FileId, before: u64) -> Result<(), SyncError> {
        let listing = consistent_list(self.api, &folder, before).await?;
        if walk.mode.skips_inconsistent_listing() && !listing.consistent {
            return Ok(());
        }
        let (folder_row, stored_children) =
            self.store.read(|tx| Ok((db::row(tx, &folder)?, db::children(tx, &folder)?)))?;
        walk.pass.guards.push(Guard::Row(folder.clone(), folder_row));
        walk.pass.listed.push((folder.clone(), listing.consistent));

        let remote_ids: HashSet<&FileId> = listing.items.iter().map(|i| &i.file_id).collect();
        for remote in &listing.items {
            let stored = match stored_children.iter().find(|s| s.item.file_id == remote.file_id) {
                Some(s) => Some(s.clone()),
                None => {
                    let elsewhere = self.store.row(&remote.file_id)?;
                    walk.pass.guards.push(Guard::Row(remote.file_id.clone(), elsewhere.clone()));
                    elsewhere
                }
            };
            walk.compare(&folder, remote, stored);
        }
        walk.seen.extend(remote_ids.iter().map(|id| (*id).clone()));
        for gone in stored_children.iter().filter(|s| !remote_ids.contains(&s.item.file_id)) {
            walk.missing.insert(gone.item.file_id.clone());
            walk.pass.deletes.push(Delete { id: gone.item.file_id.clone(), origin: Some(folder.clone()) });
        }
        walk.pass.guards.push(Guard::Children(folder, stored_children));
        Ok(())
    }
}

/// A folder listing and whether the folder's `change_id` stayed the same while it was listed.
struct Listing {
    items: Vec<Item>,
    consistent: bool,
}

/// Lists `folder`, then reads its `change_id` again. When it differs from `before`, lists once more
/// with the new value as `before` (at most two listings). Returns the last listing.
async fn consistent_list<D: DriveRead>(
    api: &Counted<'_, D>,
    folder: &FileId,
    mut before: u64,
) -> Result<Listing, DriveError> {
    let mut items = api.list(folder).await?;
    let mut after = api.get(folder).await?.change_id;
    if after != before {
        before = after;
        items = api.list(folder).await?;
        after = api.get(folder).await?.change_id;
    }
    Ok(Listing { items, consistent: after == before })
}

impl Walk {
    fn new(pass: ViewPass, mode: Mode) -> Self {
        Self {
            pass,
            mode,
            queue: VecDeque::new(),
            listed: HashSet::new(),
            seen: HashSet::new(),
            missing: HashSet::new(),
        }
    }

    fn compare(&mut self, folder: &FileId, remote: &Item, stored: Option<Row>) {
        let Some(row) = stored else {
            self.pass.upserts.push(Upsert { item: remote.clone(), origin: Some(folder.clone()), stored: None });
            return;
        };
        let change_id_changed = row.item.change_id != remote.change_id;
        if self.mode.follows_change_ids()
            && remote.kind == ItemKind::Folder
            && row.enumerated
            && change_id_changed
            && !self.listed.contains(&remote.file_id)
        {
            self.queue.push_back((remote.file_id.clone(), remote.change_id));
        }
        if !same_visible(&row.item, remote) {
            let item = self.mode.stored_item(&row, remote);
            self.pass.upserts.push(Upsert { item, origin: Some(folder.clone()), stored: Some(row) });
        } else if self.mode.follows_change_ids() && change_id_changed {
            self.pass.touches.push((remote.file_id.clone(), remote.change_id));
        }
    }
}
