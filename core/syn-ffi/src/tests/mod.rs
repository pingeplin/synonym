//! Acceptance tests S1–S70 of spec 2611.0006 against `Core<FakeWrite>` and a real `SyncStore`.

mod branches;
mod edge;
mod errors;
mod fake;
mod happy;
mod other;
mod permission;
mod prefetch;
mod quota;
mod relay;
mod transport;

use std::path::PathBuf;
use std::sync::Arc;

use drive_model::FileId;
use sync_core::testing::FakeDrive;
use sync_core::{Poller, StoreConfig, SyncStore};

use crate::Secrets;
use crate::cancel::CancelToken;
use crate::core::{Core, CoreParts};
use crate::prefetch::PrefetchConfig;
use fake::{FakeConnection, FakeLogin, FakeWrite, RecordingSink};

pub const PASSWORD: &str = "pw-test";
pub const ACCOUNT: &str = "tester";

pub struct Options {
    pub page_size: u32,
    pub store_config: StoreConfig,
    pub secrets: Option<Secrets>,
    pub prefetch: PrefetchConfig,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            page_size: 500,
            store_config: StoreConfig::default(),
            secrets: Some(secrets()),
            prefetch: PrefetchConfig { limit: 0, ..PrefetchConfig::default() },
        }
    }
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub drive: FakeWrite,
    pub login: Arc<FakeLogin>,
    pub connection: Arc<FakeConnection>,
    pub core: Core<FakeWrite>,
}

pub fn secrets() -> Secrets {
    Secrets { password: PASSWORD.into(), device_name: None, did: None }
}

impl Env {
    pub fn new() -> Self {
        Self::with(Options::default())
    }

    pub fn with(options: Options) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let drive = FakeWrite::new();
        let (core, login, connection) = Self::core_on(&dir.path().join("sync.sqlite"), &drive, &options);
        Env { dir, drive, login, connection, core }
    }

    /// Another `Core` (another process) on the same store file and NAS.
    pub fn second_core(&self) -> Core<FakeWrite> {
        Self::core_on(&self.store_path(), &self.drive, &Options::default()).0
    }

    fn core_on(
        path: &std::path::Path,
        drive: &FakeWrite,
        options: &Options,
    ) -> (Core<FakeWrite>, Arc<FakeLogin>, Arc<FakeConnection>) {
        let login = FakeLogin::new(drive.clone());
        let connection = Arc::new(FakeConnection::default());
        drive.send_requests_through(connection.clone());
        let core = Core::new(CoreParts {
            store_path: path.to_owned(),
            store_config: options.store_config.clone(),
            page_size: options.page_size,
            credentials: options.secrets.as_ref().map(|s| s.credentials(ACCOUNT)),
            login: login.clone(),
            connection: connection.clone(),
            prefetch: options.prefetch.clone(),
        })
        .unwrap();
        (core, login, connection)
    }

    pub fn store_path(&self) -> PathBuf {
        self.dir.path().join("sync.sqlite")
    }

    /// A separate handle on the store file, for assertions.
    pub fn store(&self) -> SyncStore {
        SyncStore::open(&self.store_path(), StoreConfig::default()).unwrap()
    }

    pub fn fake(&self) -> &FakeDrive {
        &self.drive.drive
    }

    pub fn my_drive(&self) -> FileId {
        self.fake().my_drive()
    }

    /// "已同步的 store": one `Poller::poll_once` that bypasses the counted `FakeWrite`.
    pub async fn sync(&self) {
        let store = SyncStore::open(&self.store_path(), StoreConfig::default()).unwrap();
        Poller::new(store, self.fake().clone()).poll_once().await.unwrap();
    }

    /// Records `folder` as listed, bypassing the counted `FakeWrite`.
    pub fn list_into_store(&self, folder: &FileId) {
        self.store().record_enumeration(folder, &self.fake().children(folder)).unwrap();
    }

    pub fn local_file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn dest_dir(&self) -> PathBuf {
        let dir = self.dir.path().join("dest");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub fn dest_entries(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.dest_dir()).unwrap().map(|e| e.unwrap().path()).collect()
    }
}

pub fn token() -> Arc<CancelToken> {
    CancelToken::new()
}

pub fn sink() -> Arc<RecordingSink> {
    Arc::new(RecordingSink::default())
}

pub fn ids(items: &[crate::FpItem]) -> Vec<String> {
    items.iter().map(|i| i.id.clone()).collect()
}
