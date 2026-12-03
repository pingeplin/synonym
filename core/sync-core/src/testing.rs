//! In-memory `DriveRead` test double. Every rule cites docs/research/live-probe-2026-11-09.md
//! or an assumption id of spec 2611.0005; behavior without a source is not modeled.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use drive_model::{Capabilities, DriveError, DriveRead, FileId, Item, ItemKind, View, ViewKind};

pub fn capabilities_from_bytes(bytes: [u8; 2]) -> Capabilities {
    Capabilities::from_bytes(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    ListViews,
    List(FileId),
    Get(FileId),
}

type Hook = Arc<dyn Fn(&FakeDrive) + Send + Sync>;

/// A cheap handle; clones share one drive.
#[derive(Clone)]
pub struct FakeDrive {
    state: Arc<Mutex<State>>,
}

struct FakeView {
    view: View,
    counter: u64,
}

struct State {
    views: Vec<FakeView>,
    items: HashMap<FileId, Item>,
    next_id: u64,
    ops: u64,
    calls: Vec<Call>,
    failing_calls: HashSet<usize>,
    failing_lists: HashMap<FileId, usize>,
    after_list: HashMap<FileId, Hook>,
}

const MY_DRIVE: &str = "mydrive";

fn capabilities() -> Capabilities {
    Capabilities { can_read: true, can_write: true, can_download: true, can_rename: true, ..Capabilities::default() }
}

fn content_hash(content: &str) -> String {
    format!("hash:{content}")
}

impl Default for FakeDrive {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDrive {
    /// A drive with only My Drive.
    pub fn new() -> Self {
        let drive = FakeDrive {
            state: Arc::new(Mutex::new(State {
                views: Vec::new(),
                items: HashMap::new(),
                next_id: 1,
                ops: 0,
                calls: Vec::new(),
                failing_calls: HashSet::new(),
                failing_lists: HashMap::new(),
                after_list: HashMap::new(),
            })),
        };
        drive.add_view(FileId::new(MY_DRIVE), "My Drive", ViewKind::MyDrive);
        drive
    }

    pub fn my_drive(&self) -> FileId {
        FileId::new(MY_DRIVE)
    }

    pub fn add_team_folder(&self, name: &str) -> FileId {
        let id = self.state().new_id("team");
        self.add_view(id.clone(), name, ViewKind::TeamFolder);
        id
    }

    /// Each view has its own counter (§1: My Drive 16, team folder `video` 174).
    /// A view root's own item has `parent_id` "0" and an empty name (§7.1, `Files get /mydrive`).
    /// Team folder roots get the same shape [ASSUMPTION: measured only for My Drive; `sync-core`
    /// replaces both fields with `ROOT_CONTAINER` and `View.name`, so the shape does not matter].
    fn add_view(&self, root: FileId, name: &str, kind: ViewKind) {
        let mut s = self.state();
        let counter = 1;
        s.items.insert(
            root.clone(),
            Item {
                file_id: root.clone(),
                parent_id: FileId::new("0"),
                name: String::new(),
                kind: ItemKind::Folder,
                size: 0,
                hash: String::new(),
                change_id: counter,
                modified_time: 0,
                capabilities: capabilities(),
            },
        );
        s.views.push(FakeView { view: View { name: name.into(), root, kind }, counter });
    }

    pub fn remove_view(&self, root: &FileId) {
        let mut s = self.state();
        s.views.retain(|v| &v.view.root != root);
        for id in s.subtree(root) {
            s.items.remove(&id);
        }
    }

    /// Test control: `list_views` returns this view first.
    pub fn move_view_to_front(&self, root: &FileId) {
        let mut s = self.state();
        let at = s.views.iter().position(|v| &v.view.root == root).expect("view");
        let view = s.views.remove(at);
        s.views.insert(0, view);
    }

    pub fn rename_view(&self, root: &FileId, name: &str) {
        let mut s = self.state();
        let view = s.views.iter_mut().find(|v| &v.view.root == root).expect("view");
        view.view.name = name.into();
    }

    pub fn create_folder(&self, parent: &FileId, name: &str) -> FileId {
        self.create(parent, name, ItemKind::Folder, "")
    }

    pub fn create_file(&self, parent: &FileId, name: &str, content: &str) -> FileId {
        self.create(parent, name, ItemKind::File, content)
    }

    /// New item and every ancestor get the view's new counter value (§1 "建立").
    fn create(&self, parent: &FileId, name: &str, kind: ItemKind, content: &str) -> FileId {
        let mut s = self.state();
        assert!(s.items.contains_key(parent), "no parent {parent}");
        let id = s.new_id("f");
        let value = s.bump(parent, std::iter::once(parent.clone()));
        let modified_time = s.ops as i64;
        let (size, hash) = match kind {
            ItemKind::File => (content.len() as u64, content_hash(content)),
            ItemKind::Folder => (0, String::new()),
        };
        s.items.insert(
            id.clone(),
            Item {
                file_id: id.clone(),
                parent_id: parent.clone(),
                name: name.into(),
                kind,
                size,
                hash,
                change_id: value,
                modified_time,
                capabilities: capabilities(),
            },
        );
        id
    }

    /// New content: `hash` changes (§2), `file_id` stays (§7.2 #5), the item's own `change_id` changes
    /// (§7.2 A4) and every ancestor's too (§1 "修改").
    pub fn modify(&self, id: &FileId, content: &str) {
        let modified_time = self.state().ops as i64 + 1;
        self.upload_version(id, content, modified_time);
    }

    /// Like `modify`, but the uploader chooses `modified_time` (§7.2 "`modified_time` 保留"), so a new
    /// version can keep the old `modified_time`, or keep the old content with a new `modified_time`.
    pub fn upload_version(&self, id: &FileId, content: &str, modified_time: i64) {
        let mut s = self.state();
        let value = s.bump(id, std::iter::empty());
        let item = s.items.get_mut(id).expect("item");
        item.hash = content_hash(content);
        item.size = content.len() as u64;
        item.modified_time = modified_time;
        item.change_id = value;
    }

    /// `file_id` and `hash` stay (§2 folders, §7.2 #5 and #6 files); own and ancestor `change_id` change
    /// (§7.2 A4, §1 "改名").
    pub fn rename(&self, id: &FileId, name: &str) {
        let mut s = self.state();
        let value = s.bump(id, std::iter::empty());
        let item = s.items.get_mut(id).expect("item");
        item.name = name.into();
        item.change_id = value;
    }

    /// Every ancestor's `change_id` changes (§1 "刪除"); the item and its descendants leave `list`
    /// (§7.2 A7) and `get` (§7.3c: `get` of a recycled item is `NotFound` in `syno-drive`).
    pub fn delete(&self, id: &FileId) {
        let mut s = self.state();
        s.bump(id, std::iter::empty());
        for gone in s.subtree(id) {
            s.items.remove(&gone);
        }
    }

    /// Same-view move. `file_id` stays (§2; `syno-drive` moves with `autorename`, §7.3a); source and
    /// destination ancestors change (§1 "移動"); the item's own `change_id` changes [ASSUMPTION A4].
    pub fn move_to(&self, id: &FileId, new_parent: &FileId) {
        let mut s = self.state();
        assert_eq!(s.view_index(id), s.view_index(new_parent), "move_to stays in one view; use cross_view_move");
        let destination: Vec<FileId> = std::iter::once(new_parent.clone()).chain(s.ancestors(new_parent)).collect();
        let value = s.bump(id, destination.into_iter());
        let item = s.items.get_mut(id).expect("item");
        item.parent_id = new_parent.clone();
        item.change_id = value;
    }

    /// Test-only ("Cross-view move merges into an update"): move into another view with the same `file_id` [ASSUMPTION A8]. Both views'
    /// counters advance along their paths.
    pub fn cross_view_move(&self, id: &FileId, new_parent: &FileId) {
        let mut s = self.state();
        assert_ne!(s.view_index(id), s.view_index(new_parent), "cross_view_move changes views");
        s.bump(id, std::iter::empty());
        let value = s.bump(new_parent, std::iter::once(new_parent.clone()));
        let item = s.items.get_mut(id).expect("item");
        item.parent_id = new_parent.clone();
        item.change_id = value;
    }

    /// Test-only ("Reconcile finds a missed change"): changes visible fields without touching any `change_id`. Deliberately breaks §1.
    pub fn silent_edit(&self, id: &FileId, content: &str) {
        let mut s = self.state();
        let item = s.items.get_mut(id).expect("item");
        item.hash = content_hash(content);
        item.size = content.len() as u64;
    }

    /// Test-only (spec 2611.0006 "View roots cannot be renamed moved or deleted"): replaces an item's `capabilities` without touching any
    /// `change_id`, so set them before a poll or `list` reads the item.
    pub fn set_capabilities(&self, id: &FileId, capabilities: Capabilities) {
        self.state().items.get_mut(id).expect("item").capabilities = capabilities;
    }

    /// The `n`-th `DriveRead` call (1-based, counted from the start) fails with `DriveError::Network`.
    pub fn fail_call(&self, n: usize) {
        self.state().failing_calls.insert(n);
    }

    /// The next `list(folder)` fails with `DriveError::Network`.
    pub fn fail_next_list(&self, folder: &FileId) {
        *self.state().failing_lists.entry(folder.clone()).or_default() += 1;
    }

    /// Test-only ("Folder change during listing is listed again"): runs `hook` after each `list(folder)` and before the caller's next call.
    pub fn on_after_list(&self, folder: &FileId, hook: impl Fn(&FakeDrive) + Send + Sync + 'static) {
        self.state().after_list.insert(folder.clone(), Arc::new(hook));
    }

    pub fn clear_after_list(&self, folder: &FileId) {
        self.state().after_list.remove(folder);
    }

    pub fn calls(&self) -> Vec<Call> {
        self.state().calls.clone()
    }

    pub fn list_calls(&self, folder: &FileId) -> usize {
        self.state().calls.iter().filter(|c| **c == Call::List(folder.clone())).count()
    }

    /// Current children, without recording a call.
    pub fn children(&self, folder: &FileId) -> Vec<Item> {
        self.state().children(folder)
    }

    /// Current item, without recording a call.
    pub fn item(&self, id: &FileId) -> Option<Item> {
        self.state().items.get(id).cloned()
    }

    pub fn views(&self) -> Vec<View> {
        self.state().views.iter().map(|v| v.view.clone()).collect()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn record(&self, call: Call) -> Result<(), DriveError> {
        let mut s = self.state();
        s.calls.push(call.clone());
        let n = s.calls.len();
        let list_fails = match &call {
            Call::List(folder) => match s.failing_lists.get_mut(folder) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if s.failing_calls.remove(&n) || list_fails {
            return Err(DriveError::Network(format!("injected failure of call {n}")));
        }
        Ok(())
    }
}

impl State {
    fn new_id(&mut self, prefix: &str) -> FileId {
        self.next_id += 1;
        FileId::new(format!("{prefix}{}", self.next_id))
    }

    fn children(&self, folder: &FileId) -> Vec<Item> {
        let mut out: Vec<Item> = self.items.values().filter(|i| &i.parent_id == folder).cloned().collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then(a.file_id.cmp(&b.file_id)));
        out
    }

    fn subtree(&self, id: &FileId) -> Vec<FileId> {
        let mut out = vec![id.clone()];
        let mut i = 0;
        while i < out.len() {
            let next: Vec<FileId> = self.children(&out[i]).into_iter().map(|c| c.file_id).collect();
            out.extend(next);
            i += 1;
        }
        out
    }

    /// Parent chain of `id` up to and including the view root.
    fn ancestors(&self, id: &FileId) -> Vec<FileId> {
        let mut out = Vec::new();
        let mut current = self.items.get(id).expect("item").parent_id.clone();
        while let Some(item) = self.items.get(&current) {
            out.push(current.clone());
            current = item.parent_id.clone();
        }
        out
    }

    fn view_index(&self, id: &FileId) -> usize {
        let root = self.ancestors(id).pop().unwrap_or_else(|| id.clone());
        self.views.iter().position(|v| v.view.root == root).expect("item belongs to a view")
    }

    /// Advances the counter of `item`'s view by a varying amount (§1: the step is not fixed, 10 → 12,
    /// 10 → 13) and writes the new value to `extra` and to every ancestor of `item` (§1).
    fn bump(&mut self, item: &FileId, extra: impl Iterator<Item = FileId>) -> u64 {
        let view = self.view_index(item);
        self.ops += 1;
        let step = 1 + self.ops % 3;
        self.views[view].counter += step;
        let value = self.views[view].counter;
        let ids: Vec<FileId> = self.ancestors(item).into_iter().chain(extra).collect();
        for id in ids {
            self.items.get_mut(&id).expect("ancestor").change_id = value;
        }
        value
    }
}

#[async_trait]
impl DriveRead for FakeDrive {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.record(Call::ListViews)?;
        Ok(self.views())
    }

    /// All children at once; paging is inside the real `DriveRead::list` (spec 2611.0005).
    /// A folder that does not exist gives `NotFound` [ASSUMPTION: measured only for `get` (§7.3c,
    /// 1003, which `syno-drive` maps to `NotFound`); `sync-core` treats any `list` error as a failed view].
    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.record(Call::List(folder.clone()))?;
        let (items, hook) = {
            let s = self.state();
            if !s.items.contains_key(folder) {
                return Err(DriveError::NotFound);
            }
            (s.children(folder), s.after_list.get(folder).cloned())
        };
        if let Some(hook) = hook {
            hook(self);
        }
        Ok(items)
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.record(Call::Get(id.clone()))?;
        self.state().items.get(id).cloned().ok_or(DriveError::NotFound)
    }
}
