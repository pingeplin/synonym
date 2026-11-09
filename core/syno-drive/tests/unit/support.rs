use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use drive_model::{DriveError, Progress, UploadJournal, UploadKey, UploadRequest};
use secrecy::SecretString;
use syno_drive::{Channels, Credentials, DriveClient, DriveConfig, Session, Transport};

use crate::mock_nas::{MockNas, TestClock};

pub const MIB: usize = 1024 * 1024;
pub const KIB: usize = 1024;
pub const ACCOUNT: &str = "alice";
pub const PASSWORD: &str = "unit-password-P";

pub const CONTROL_AGENT: &str = "hm-test-control";
pub const TRANSFER_AGENT: &str = "hm-test-transfer";

fn channels(url: url::Url) -> Channels {
    Channels {
        base_url: url,
        control: reqwest::Client::builder().user_agent(CONTROL_AGENT).build().unwrap(),
        transfer: reqwest::Client::builder().user_agent(TRANSFER_AGENT).build().unwrap(),
    }
}

/// Serves address A until `switch_to_b`; counts reports from the client.
pub struct TestTransport {
    a: Channels,
    b: Mutex<Option<Channels>>,
    use_b: AtomicBool,
    pub successes: AtomicUsize,
    pub failures: AtomicUsize,
}

impl TestTransport {
    pub fn new(url: url::Url) -> Arc<Self> {
        Arc::new(Self {
            a: channels(url),
            b: Mutex::new(None),
            use_b: AtomicBool::new(false),
            successes: AtomicUsize::new(0),
            failures: AtomicUsize::new(0),
        })
    }

    pub fn switch_to(&self, url: url::Url) {
        *self.b.lock().unwrap() = Some(channels(url));
        self.use_b.store(true, Ordering::SeqCst);
    }

    pub fn reset_counts(&self) {
        self.successes.store(0, Ordering::SeqCst);
        self.failures.store(0, Ordering::SeqCst);
    }

    pub fn counts(&self) -> (usize, usize) {
        (self.successes.load(Ordering::SeqCst), self.failures.load(Ordering::SeqCst))
    }
}

#[async_trait]
impl Transport for TestTransport {
    async fn current(&self) -> Result<Channels, DriveError> {
        if self.use_b.load(Ordering::SeqCst) {
            return Ok(self.b.lock().unwrap().clone().unwrap());
        }
        Ok(self.a.clone())
    }
    fn report_success(&self) {
        self.successes.fetch_add(1, Ordering::SeqCst);
    }
    fn report_failure(&self) {
        self.failures.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct Env {
    pub nas: MockNas,
    pub clock: Arc<TestClock>,
    pub transport: Arc<TestTransport>,
    pub dir: tempfile::TempDir,
}

pub async fn env() -> Env {
    let clock = Arc::new(TestClock::new());
    let nas = MockNas::start(clock.clone()).await;
    {
        let mut s = nas.state();
        s.account = ACCOUNT.into();
        s.password = PASSWORD.into();
    }
    let transport = TestTransport::new(nas.url(0));
    Env { nas, clock, transport, dir: tempfile::tempdir().unwrap() }
}

pub fn credentials() -> Credentials {
    Credentials { account: ACCOUNT.into(), password: SecretString::from(PASSWORD.to_owned()), device: None }
}

impl Env {
    pub async fn session(&self) -> Session {
        Session::connect(self.transport.clone(), credentials(), None).await.unwrap().0
    }

    pub async fn client_with(&self, cfg: DriveConfig) -> DriveClient {
        DriveClient::new(self.session().await, cfg, self.clock.clone())
    }

    pub async fn client(&self) -> DriveClient {
        self.client_with(DriveConfig::default()).await
    }

    pub fn local_file(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn upload_request(&self, parent: &str, name: &str, content: &[u8], modified_time: i64) -> UploadRequest {
        UploadRequest {
            local_path: self.local_file(name, content),
            parent: parent.into(),
            name: name.to_owned(),
            modified_time,
        }
    }
}

pub fn chunked(chunk: usize) -> DriveConfig {
    DriveConfig { chunk_size: chunk as u64, ..DriveConfig::default() }
}

pub fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed).rotate_left((i / 251) as u32 % 8)).collect()
}

#[derive(Default)]
pub struct MemJournal {
    pub entries: Mutex<HashMap<UploadKey, String>>,
    pub saved: Mutex<Vec<String>>,
    pub fail_save: bool,
    pub fail_load: bool,
    pub fail_remove: bool,
}

impl MemJournal {
    pub fn with(key: UploadKey, tmp_id: &str) -> Self {
        let journal = Self::default();
        journal.entries.lock().unwrap().insert(key, tmp_id.to_owned());
        journal
    }

    pub fn only_tmp_id(&self) -> Option<String> {
        let entries = self.entries.lock().unwrap();
        assert!(entries.len() <= 1, "journal has {} entries", entries.len());
        entries.values().next().cloned()
    }
}

impl UploadJournal for MemJournal {
    fn load(&self, key: &UploadKey) -> Result<Option<String>, DriveError> {
        if self.fail_load {
            return Err(DriveError::Journal("database locked".into()));
        }
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &UploadKey, tmp_id: &str) -> Result<(), DriveError> {
        if self.fail_save {
            return Err(DriveError::Journal("disk full".into()));
        }
        self.saved.lock().unwrap().push(tmp_id.to_owned());
        self.entries.lock().unwrap().insert(key.clone(), tmp_id.to_owned());
        Ok(())
    }
    fn remove(&self, key: &UploadKey) -> Result<(), DriveError> {
        if self.fail_remove {
            return Err(DriveError::Journal("database locked".into()));
        }
        self.entries.lock().unwrap().remove(key);
        Ok(())
    }
}

#[derive(Default)]
pub struct TestProgress {
    pub updates: Mutex<Vec<(u64, u64)>>,
    pub cancel_after: Option<u64>,
    pub cancelled: AtomicBool,
}

impl TestProgress {
    pub fn cancelling_after(done: u64) -> Self {
        Self { cancel_after: Some(done), ..Self::default() }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn last(&self) -> Option<(u64, u64)> {
        self.updates.lock().unwrap().last().copied()
    }
}

impl Progress for TestProgress {
    fn update(&self, done: u64, total: u64) {
        self.updates.lock().unwrap().push((done, total));
    }
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
            || self.cancel_after.is_some_and(|limit| self.last().is_some_and(|(done, _)| done > limit))
    }
}
