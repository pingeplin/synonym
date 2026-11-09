use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::UNIX_EPOCH;

use drive_model::{FileId, Item, ItemKind};
use proptest::collection::vec;
use proptest::prelude::*;
use sync_core::{Changes, ROOT_CONTAINER};

use crate::support::Env;

#[derive(Debug, Clone)]
enum Op {
    Create { parent: usize, folder: bool },
    Modify(usize),
    Delete(usize),
    Rename(usize),
    Move { item: usize, dest: usize },
    Poll,
    Reconcile,
    Enumerate(usize),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (any::<usize>(), any::<bool>()).prop_map(|(parent, folder)| Op::Create { parent, folder }),
        2 => any::<usize>().prop_map(Op::Modify),
        1 => any::<usize>().prop_map(Op::Delete),
        1 => any::<usize>().prop_map(Op::Rename),
        2 => (any::<usize>(), any::<usize>()).prop_map(|(item, dest)| Op::Move { item, dest }),
        3 => Just(Op::Poll),
        1 => Just(Op::Reconcile),
        2 => any::<usize>().prop_map(Op::Enumerate),
    ]
}

type Visible = (String, FileId, bool, u64, String, i64, [u8; 2]);

fn visible(i: &Item) -> Visible {
    (
        i.name.clone(),
        i.parent_id.clone(),
        i.kind == ItemKind::Folder,
        i.size,
        i.hash.clone(),
        i.modified_time,
        i.capabilities.to_bytes(),
    )
}

/// What Finder believes: the first enumeration, then every journal delta and re-enumeration in order.
struct Finder(BTreeMap<FileId, Item>);

impl Finder {
    fn apply(&mut self, changes: Changes) {
        for item in changes.updated {
            self.0.insert(item.file_id.clone(), item);
        }
        for id in changes.deleted {
            self.0.remove(&id);
        }
    }

    fn enumerated(&mut self, folder: &FileId, children: &[Item]) {
        let fresh: HashSet<&FileId> = children.iter().map(|c| &c.file_id).collect();
        for child in children {
            self.0.insert(child.file_id.clone(), child.clone());
        }
        let stale: Vec<FileId> = self
            .0
            .values()
            .filter(|i| &i.parent_id == folder && !fresh.contains(&i.file_id))
            .map(|i| i.file_id.clone())
            .collect();
        let mut pending = stale;
        while let Some(id) = pending.pop() {
            self.0.remove(&id);
            pending.extend(
                self.0.values().filter(|i| i.parent_id == id && !fresh.contains(&i.file_id)).map(|i| i.file_id.clone()),
            );
        }
    }

    fn visible(&self) -> BTreeMap<FileId, Visible> {
        self.0.iter().map(|(id, i)| (id.clone(), visible(i))).collect()
    }
}

/// Every stored item reachable from the domain root, and the enumerated folders among them.
fn stored(env: &Env) -> (BTreeMap<FileId, Item>, Vec<FileId>) {
    let mut items = BTreeMap::new();
    let mut enumerated = Vec::new();
    let mut queue = VecDeque::from([FileId::new(ROOT_CONTAINER)]);
    while let Some(folder) = queue.pop_front() {
        let Some(children) = env.store.children(&folder).unwrap() else { continue };
        if folder.as_str() != ROOT_CONTAINER {
            enumerated.push(folder);
        }
        for child in children {
            if child.kind == ItemKind::Folder {
                queue.push_back(child.file_id.clone());
            }
            items.insert(child.file_id.clone(), child);
        }
    }
    (items, enumerated)
}

fn remote_items(env: &Env) -> Vec<Item> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([env.root()]);
    while let Some(folder) = queue.pop_front() {
        for child in env.fake.children(&folder) {
            if child.kind == ItemKind::Folder {
                queue.push_back(child.file_id.clone());
            }
            out.push(child);
        }
    }
    out
}

fn remote_folders(env: &Env) -> Vec<FileId> {
    let mut out = vec![env.root()];
    out.extend(remote_items(env).into_iter().filter(|i| i.kind == ItemKind::Folder).map(|i| i.file_id));
    out
}

fn pick<T: Clone>(items: &[T], n: usize) -> Option<T> {
    (!items.is_empty()).then(|| items[n % items.len()].clone())
}

fn assert_store_matches_nas(env: &Env, finder: &Finder) {
    let (items, enumerated) = stored(env);
    for folder in enumerated {
        let mut local: Vec<Visible> = env.store.children(&folder).unwrap().unwrap().iter().map(visible).collect();
        let mut remote: Vec<Visible> = env.fake.children(&folder).iter().map(visible).collect();
        local.sort();
        remote.sort();
        assert_eq!(local, remote, "children of enumerated folder {folder}");
    }
    let store_view: BTreeMap<FileId, Visible> = items.iter().map(|(id, i)| (id.clone(), visible(i))).collect();
    assert_eq!(finder.visible(), store_view, "Finder's journal-built state differs from the store");
}

struct Run {
    env: Env,
    finder: Finder,
    anchor: sync_core::Anchor,
    names: usize,
    remote_changed: bool,
}

impl Run {
    fn name(&mut self) -> String {
        self.names += 1;
        format!("n{}", self.names)
    }

    fn create(&mut self, parent: usize, folder: bool) {
        let parent = pick(&remote_folders(&self.env), parent).unwrap();
        let name = self.name();
        if folder {
            self.env.fake.create_folder(&parent, &name);
        } else {
            self.env.fake.create_file(&parent, &name, &name);
        }
    }

    fn take_changes(&mut self) {
        let changes = self.env.changes(self.anchor);
        self.anchor = changes.next;
        self.finder.apply(changes);
    }

    fn enumerate(&mut self, n: usize) {
        let (items, _) = stored(&self.env);
        let folders: Vec<FileId> = std::iter::once(self.env.root())
            .chain(items.values().filter(|i| i.kind == ItemKind::Folder).map(|i| i.file_id.clone()))
            .filter(|id| self.env.fake.item(id).is_some())
            .collect();
        let Some(folder) = pick(&folders, n) else { return };
        let children = self.env.fake.children(&folder);
        self.env.store.record_enumeration(&folder, &children).unwrap();
        self.finder.enumerated(&folder, &children);
    }

    async fn step(&mut self, op: Op) {
        let items = remote_items(&self.env);
        let files: Vec<FileId> = items.iter().filter(|i| i.kind == ItemKind::File).map(|i| i.file_id.clone()).collect();
        let all: Vec<FileId> = items.iter().map(|i| i.file_id.clone()).collect();
        match op {
            Op::Create { parent, folder } => {
                self.create(parent, folder);
                self.remote_changed = true;
            }
            Op::Modify(n) => {
                if let Some(f) = pick(&files, n) {
                    let content = self.name();
                    self.env.fake.modify(&f, &content);
                    self.remote_changed = true;
                }
            }
            Op::Delete(n) => {
                if let Some(id) = pick(&all, n) {
                    self.env.fake.delete(&id);
                    self.remote_changed = true;
                }
            }
            Op::Rename(n) => {
                if let Some(id) = pick(&all, n) {
                    let name = self.name();
                    self.env.fake.rename(&id, &name);
                    self.remote_changed = true;
                }
            }
            Op::Move { item, dest } => {
                let Some(id) = pick(&all, item) else { return };
                let below = subtree(&items, &id);
                let parent = self.env.fake.item(&id).unwrap().parent_id;
                let targets: Vec<FileId> =
                    remote_folders(&self.env).into_iter().filter(|f| !below.contains(f) && *f != parent).collect();
                if let Some(target) = pick(&targets, dest) {
                    self.env.fake.move_to(&id, &target);
                    self.remote_changed = true;
                }
            }
            Op::Poll => {
                self.env.poll().await;
                self.take_changes();
                assert_store_matches_nas(&self.env, &self.finder);
                self.remote_changed = false;
            }
            Op::Reconcile => {
                let report = self.env.poller.reconcile(UNIX_EPOCH).await.unwrap();
                self.take_changes();
                if !self.remote_changed {
                    assert!(report.discrepancies.is_empty(), "polling missed {:?}", report.discrepancies);
                }
            }
            Op::Enumerate(n) => self.enumerate(n),
        }
    }
}

fn subtree(items: &[Item], id: &FileId) -> HashSet<FileId> {
    let mut out = HashSet::from([id.clone()]);
    let mut grew = true;
    while grew {
        grew = false;
        for i in items {
            if out.contains(&i.parent_id) && out.insert(i.file_id.clone()) {
                grew = true;
            }
        }
    }
    out
}

async fn run(initial: Vec<(usize, bool)>, listed: Vec<usize>, ops: Vec<Op>) {
    let env = Env::new();
    let root = env.root();
    let mut run = Run { finder: Finder(BTreeMap::new()), anchor: env.anchor(), env, names: 0, remote_changed: false };
    for (parent, folder) in initial {
        run.create(parent, folder);
    }
    run.env.poll().await;
    run.env.enumerate(&root);
    for n in listed {
        let (items, _) = stored(&run.env);
        let unlisted: Vec<FileId> = items
            .values()
            .filter(|i| i.kind == ItemKind::Folder && run.env.store.children(&i.file_id).unwrap().is_none())
            .map(|i| i.file_id.clone())
            .collect();
        if let Some(folder) = pick(&unlisted, n) {
            run.env.enumerate(&folder);
        }
    }
    run.env.poll().await;
    run.finder = Finder(stored(&run.env).0);
    run.anchor = run.env.anchor();
    for op in ops {
        run.step(op).await;
    }
    run.step(Op::Poll).await;
    run.step(Op::Reconcile).await;
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn s24_random_operations_never_lose_or_invent_a_change(
        initial in vec((any::<usize>(), any::<bool>()), 0..12),
        listed in vec(any::<usize>(), 0..6),
        ops in vec(op(), 1..30),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(run(initial, listed, ops));
    }
}
