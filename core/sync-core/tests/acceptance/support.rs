use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Once;

use drive_model::{FileId, Item, ItemKind};
use sync_core::testing::{FakeDrive, capabilities_from_bytes};
use sync_core::{Anchor, Changes, PollReport, Poller, StoreConfig, SyncStore};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

/// A HostApp `Poller` and an extension `SyncStore` on one database file, over one `FakeDrive`.
pub struct Env {
    pub dir: tempfile::TempDir,
    pub fake: FakeDrive,
    pub poller: Poller<FakeDrive>,
    pub store: SyncStore,
}

impl Env {
    pub fn new() -> Self {
        Self::with_config(StoreConfig::default())
    }

    pub fn with_config(config: StoreConfig) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync.db");
        let fake = FakeDrive::new();
        let poller = Poller::new(SyncStore::open(&path, config.clone()).unwrap(), fake.clone());
        let store = SyncStore::open(&path, config).unwrap();
        Env { dir, fake, poller, store }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("sync.db")
    }

    pub fn root(&self) -> FileId {
        self.fake.my_drive()
    }

    /// `poll_once`, also checking that the reported request count equals the calls the NAS saw.
    pub async fn poll(&self) -> PollReport {
        let before = self.fake.calls().len();
        let report = self.poller.poll_once().await.expect("poll_once");
        assert_eq!(report.requests as usize, self.fake.calls().len() - before, "requests != actual calls");
        report
    }

    pub fn enumerate(&self, folder: &FileId) {
        self.store.record_enumeration(folder, &self.fake.children(folder)).unwrap();
    }

    /// "已同步": the views are known, `folders` (top-down) are enumerated, and one poll has run since.
    pub async fn sync(&self, folders: &[&FileId]) {
        self.poll().await;
        for folder in folders {
            self.enumerate(folder);
        }
        self.poll().await;
    }

    pub fn anchor(&self) -> Anchor {
        self.store.current_anchor().unwrap()
    }

    pub fn changes(&self, since: Anchor) -> Changes {
        self.store.changes_since(since).unwrap()
    }

    /// "基準請求數": one `list_views` plus one `get` per view.
    pub fn baseline(&self) -> u32 {
        1 + self.fake.views().len() as u32
    }

    pub async fn assert_caught_up(&self) {
        assert_eq!(self.poll().await.requests, self.baseline(), "the store has not caught up with the NAS");
    }

    pub fn stored_hash(&self, id: &FileId) -> String {
        self.store.item(id).unwrap().expect("stored item").0.hash
    }
}

pub fn ids(items: &[Item]) -> Vec<FileId> {
    let mut out: Vec<FileId> = items.iter().map(|i| i.file_id.clone()).collect();
    out.sort();
    out
}

pub fn sorted(mut ids: Vec<FileId>) -> Vec<FileId> {
    ids.sort();
    ids
}

pub fn find<'a>(items: &'a [Item], id: &FileId) -> Option<&'a Item> {
    items.iter().find(|i| &i.file_id == id)
}

/// Every column of the `item`, `journal` and `view` tables ("Network error mid-poll leaves the store unchanged" only).
pub fn dump(path: &Path) -> Vec<Vec<String>> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut out = Vec::new();
    for sql in [
        "SELECT * FROM item ORDER BY file_id",
        "SELECT * FROM journal ORDER BY seq",
        "SELECT * FROM view ORDER BY view_id",
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        let width = stmt.column_count();
        let rows = stmt
            .query_map([], |r| {
                (0..width)
                    .map(|i| r.get::<_, rusqlite::types::Value>(i).map(|v| format!("{v:?}")))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        out.push(vec![format!("-- {sql}")]);
        out.extend(rows);
    }
    out
}

thread_local! {
    static CAPTURED: RefCell<Option<Vec<(Level, String)>>> = const { RefCell::new(None) };
}

/// One global subscriber for the whole test binary. A per-thread default would race with
/// tracing's global callsite cache while other tests log in parallel.
struct ThreadCapture;

impl<S: Subscriber> Layer<S> for ThreadCapture {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        CAPTURED.with_borrow_mut(|captured| {
            if let Some(events) = captured {
                events.push((*event.metadata().level(), event.metadata().target().to_owned()));
            }
        });
    }
}

/// Records `(level, target)` of every event logged on this thread from `start` on.
pub struct LogCapture;

impl LogCapture {
    pub fn start() -> Self {
        static GLOBAL: Once = Once::new();
        GLOBAL.call_once(|| {
            tracing::subscriber::set_global_default(tracing_subscriber::registry().with(ThreadCapture)).unwrap();
        });
        CAPTURED.with_borrow_mut(|captured| *captured = Some(Vec::new()));
        LogCapture
    }

    pub fn count(&self, level: Level, target: &str) -> usize {
        CAPTURED.with_borrow(|captured| captured.iter().flatten().filter(|(l, t)| *l == level && t == target).count())
    }
}

pub const CHILD_ROLE: &str = "SYNC_CORE_TEST_CHILD";

/// Runs `role` in a new process of this test binary (see `child::child_process_entry`).
pub fn spawn_child(role: &str, envs: &[(&str, String)]) -> Child {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "child::child_process_entry", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD_ROLE, role)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.spawn().unwrap()
}

pub fn wait_ok(child: Child) {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "child process failed: {out:?}");
}

/// One line per item, for handing items to a child process.
pub fn encode_items(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| {
            let kind = if i.kind == ItemKind::Folder { "d" } else { "f" };
            let caps = u16::from_be_bytes(i.capabilities.to_bytes());
            format!(
                "{}\t{}\t{}\t{kind}\t{}\t{}\t{}\t{}\t{caps}",
                i.file_id, i.parent_id, i.name, i.size, i.hash, i.change_id, i.modified_time
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn decode_items(text: &str) -> Vec<Item> {
    text.lines()
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            let caps: u16 = f[8].parse().unwrap();
            Item {
                file_id: FileId::new(f[0]),
                parent_id: FileId::new(f[1]),
                name: f[2].into(),
                kind: if f[3] == "d" { ItemKind::Folder } else { ItemKind::File },
                size: f[4].parse().unwrap(),
                hash: f[5].into(),
                change_id: f[6].parse().unwrap(),
                modified_time: f[7].parse().unwrap(),
                capabilities: capabilities_from_bytes(caps.to_be_bytes()),
            }
        })
        .collect()
}
