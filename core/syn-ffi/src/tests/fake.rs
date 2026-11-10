//! Test doubles for `Core<D>` (spec 2611.0006, "Fake 的規則").

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use drive_model::{
    DriveError, DriveRead, DriveWrite, FileId, Item, Progress, TaskError, TaskOutcome, TaskTarget, UploadJournal,
    UploadKey, UploadRequest, View,
};
use sync_core::testing::FakeDrive;
use syno_connect::{ConnectError, RelayPolicy, Route};
use syno_drive::{Credentials, DeviceToken};
use tokio::sync::Notify;

use crate::backend::{ConnectionState, Login};
use crate::cancel::ProgressSink;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    ListViews,
    List,
    Get,
    Download,
    Upload,
    CreateFolder,
    Rename,
    MoveTo,
    Delete,
}

/// How the next `move_to` or `delete` ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The NAS did it, but the task result was lost.
    Unknown,
    /// The NAS refused with this task error code and changed nothing.
    Failed(i64),
    /// The NAS refused without listing an error.
    FailedWithoutErrors,
}

#[derive(Default)]
struct WriteState {
    calls: HashMap<Method, usize>,
    failures: HashMap<Method, VecDeque<DriveError>>,
    holds: HashMap<Method, Arc<Notify>>,
    outcomes: HashMap<Method, Outcome>,
    contents: HashMap<FileId, Vec<u8>>,
    partial_download: Option<usize>,
    connection: Option<Arc<FakeConnection>>,
}

/// `DriveWrite` over `sync_core::testing::FakeDrive` (orphan rule: a newtype, not an impl on `FakeDrive`).
/// Clones share one state.
#[derive(Clone)]
pub struct FakeWrite {
    pub drive: FakeDrive,
    state: Arc<Mutex<WriteState>>,
}

impl FakeWrite {
    pub fn new() -> Self {
        FakeWrite { drive: FakeDrive::new(), state: Arc::default() }
    }

    fn state(&self) -> MutexGuard<'_, WriteState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A file whose content `download` returns.
    pub fn add_file(&self, parent: &FileId, name: &str, content: &[u8]) -> FileId {
        let id = self.drive.create_file(parent, name, &String::from_utf8_lossy(content));
        self.state().contents.insert(id.clone(), content.to_vec());
        id
    }

    pub fn content(&self, id: &FileId) -> Option<Vec<u8>> {
        self.state().contents.get(id).cloned()
    }

    /// Every request goes over `connection`'s current route, as with `ConnectorTransport`.
    pub fn send_requests_through(&self, connection: Arc<FakeConnection>) {
        self.state().connection = Some(connection);
    }

    /// Modifies a file on the NAS side, as another client would.
    pub fn replace_content(&self, id: &FileId, content: &[u8]) {
        self.drive.modify(id, &String::from_utf8_lossy(content));
        self.state().contents.insert(id.clone(), content.to_vec());
    }

    pub fn fail_next(&self, method: Method, error: DriveError) {
        self.state().failures.entry(method).or_default().push_back(error);
    }

    /// The next call of `method` waits until the returned `Notify` is notified.
    pub fn hold_next(&self, method: Method) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        self.state().holds.insert(method, notify.clone());
        notify
    }

    pub fn next_outcome(&self, method: Method, outcome: Outcome) {
        self.state().outcomes.insert(method, outcome);
    }

    /// The next `download` writes this many bytes to `dest` before it waits or fails.
    pub fn partial_download(&self, bytes: usize) {
        self.state().partial_download = Some(bytes);
    }

    pub fn calls(&self, method: Method) -> usize {
        self.state().calls.get(&method).copied().unwrap_or(0)
    }

    pub fn total_calls(&self) -> usize {
        self.state().calls.values().sum()
    }

    /// Counts the call, waits when held, then fails when an error is queued.
    async fn enter(&self, method: Method) -> Result<(), DriveError> {
        let (hold, connection) = {
            let mut s = self.state();
            *s.calls.entry(method).or_default() += 1;
            (s.holds.remove(&method), s.connection.clone())
        };
        if let Some(connection) = connection {
            connection.request_sent();
        }
        if let Some(hold) = hold {
            hold.notified().await;
        }
        match self.state().failures.get_mut(&method).and_then(VecDeque::pop_front) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn child_named(&self, parent: &FileId, name: &str) -> Option<Item> {
        self.drive.children(parent).into_iter().find(|c| c.name == name)
    }

    fn item(&self, id: &FileId) -> Result<Item, DriveError> {
        self.drive.item(id).ok_or(DriveError::NotFound)
    }
}

/// The `TaskOutcome::Failed` of a refusing outcome; `None` for the others.
fn refused(outcome: Option<Outcome>) -> Option<TaskOutcome> {
    match outcome? {
        Outcome::Failed(code) => {
            Some(TaskOutcome::Failed { errors: vec![TaskError { code, message: "refused".into() }] })
        }
        Outcome::FailedWithoutErrors => Some(TaskOutcome::Failed { errors: Vec::new() }),
        Outcome::Unknown => None,
    }
}

fn free_name(taken: &[Item], name: &str) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) => (stem.to_owned(), format!(".{ext}")),
        None => (name.to_owned(), String::new()),
    };
    (1..).map(|n| format!("{stem} ({n}){ext}")).find(|c| taken.iter().all(|t| &t.name != c)).expect("a free name")
}

#[async_trait]
impl DriveRead for FakeWrite {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.enter(Method::ListViews).await?;
        self.drive.list_views().await
    }

    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.enter(Method::List).await?;
        self.drive.list(folder).await
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.enter(Method::Get).await?;
        self.drive.get(id).await
    }
}

#[async_trait]
impl DriveWrite for FakeWrite {
    /// Creates `dest` first, like `syno-drive`; a partial write stays when the call fails.
    async fn download(&self, id: &FileId, dest: &Path, progress: &dyn Progress) -> Result<(), DriveError> {
        let content = self.state().contents.get(id).cloned().unwrap_or_default();
        if let Some(bytes) = self.state().partial_download.take() {
            std::fs::write(dest, &content[..bytes.min(content.len())]).unwrap();
        }
        self.enter(Method::Download).await?;
        self.item(id)?;
        std::fs::write(dest, &content).map_err(|e| DriveError::LocalIo(e.to_string()))?;
        let total = content.len() as u64;
        progress.update(total, total);
        Ok(())
    }

    /// Same name in the same folder: a new version of that file (`file_id` stays, `hash` changes).
    async fn upload(
        &self,
        req: UploadRequest,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
    ) -> Result<Item, DriveError> {
        let content = std::fs::read(&req.local_path).map_err(|e| DriveError::LocalIo(e.to_string()))?;
        let key = UploadKey {
            parent: req.parent.clone(),
            name: req.name.clone(),
            size: content.len() as u64,
            modified_time: req.modified_time,
        };
        journal.save(&key, "tmp-1")?;
        self.enter(Method::Upload).await?;
        let text = String::from_utf8_lossy(&content).into_owned();
        let id = match self.child_named(&req.parent, &req.name) {
            Some(existing) => existing.file_id,
            None => self.drive.create_file(&req.parent, &req.name, &text),
        };
        self.drive.upload_version(&id, &text, req.modified_time);
        self.state().contents.insert(id.clone(), content.clone());
        journal.remove(&key)?;
        progress.update(content.len() as u64, content.len() as u64);
        self.item(&id)
    }

    async fn create_folder(&self, parent: &FileId, name: &str) -> Result<Item, DriveError> {
        self.enter(Method::CreateFolder).await?;
        let id = self.drive.create_folder(parent, name);
        self.item(&id)
    }

    async fn rename(&self, id: &FileId, name: &str) -> Result<Item, DriveError> {
        self.enter(Method::Rename).await?;
        self.item(id)?;
        self.drive.rename(id, name);
        self.item(id)
    }

    /// A name clash in the destination renames the moved item (`autorename`).
    async fn move_to(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError> {
        self.enter(Method::MoveTo).await?;
        let item = self.item(id)?;
        let outcome = self.state().outcomes.remove(&Method::MoveTo);
        if let Some(failed) = refused(outcome) {
            return Ok(failed);
        }
        let siblings = self.drive.children(new_parent);
        if siblings.iter().any(|s| s.name == item.name) {
            self.drive.rename(id, &free_name(&siblings, &item.name));
        }
        self.drive.move_to(id, new_parent);
        let moved = self.item(id)?;
        Ok(match outcome {
            Some(Outcome::Unknown) => TaskOutcome::Unknown,
            _ => TaskOutcome::Succeeded {
                targets: vec![TaskTarget {
                    file_id: moved.file_id.clone(),
                    parent_id: moved.parent_id.clone(),
                    name: moved.name.clone(),
                    path: String::new(),
                }],
            },
        })
    }

    async fn delete(&self, id: &FileId) -> Result<TaskOutcome, DriveError> {
        self.enter(Method::Delete).await?;
        self.item(id)?;
        let outcome = self.state().outcomes.remove(&Method::Delete);
        if let Some(failed) = refused(outcome) {
            return Ok(failed);
        }
        self.drive.delete(id);
        Ok(match outcome {
            Some(Outcome::Unknown) => TaskOutcome::Unknown,
            _ => TaskOutcome::Succeeded { targets: Vec::new() },
        })
    }
}

#[derive(Debug, Clone)]
pub struct LoginCall {
    pub credentials: Credentials,
    pub otp: Option<String>,
}

#[derive(Default)]
struct LoginState {
    calls: Vec<LoginCall>,
    results: VecDeque<Result<Option<DeviceToken>, DriveError>>,
    logouts: usize,
    logout_hangs: bool,
}

/// Records every login and logout; each login returns a handle on the same `FakeWrite`.
pub struct FakeLogin {
    drive: FakeWrite,
    state: Mutex<LoginState>,
}

impl FakeLogin {
    pub fn new(drive: FakeWrite) -> Arc<Self> {
        Arc::new(FakeLogin { drive, state: Mutex::default() })
    }

    fn state(&self) -> MutexGuard<'_, LoginState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queues the result of a future login; without one, a login succeeds without a token.
    pub fn next_result(&self, result: Result<Option<DeviceToken>, DriveError>) {
        self.state().results.push_back(result);
    }

    pub fn hang_logout(&self) {
        self.state().logout_hangs = true;
    }

    pub fn calls(&self) -> Vec<LoginCall> {
        self.state().calls.clone()
    }

    pub fn logins(&self) -> usize {
        self.state().calls.len()
    }

    pub fn logouts(&self) -> usize {
        self.state().logouts
    }
}

#[async_trait]
impl Login<FakeWrite> for FakeLogin {
    async fn login(
        &self,
        credentials: &Credentials,
        otp: Option<String>,
    ) -> Result<(FakeWrite, Option<DeviceToken>), DriveError> {
        let result = {
            let mut s = self.state();
            s.calls.push(LoginCall { credentials: credentials.clone(), otp });
            s.results.pop_front().unwrap_or(Ok(None))
        };
        result.map(|token| (self.drive.clone(), token))
    }

    async fn logout(&self, _client: Arc<FakeWrite>) {
        let hangs = {
            let mut s = self.state();
            s.logouts += 1;
            s.logout_hangs
        };
        if hangs {
            std::future::pending::<()>().await;
        }
    }
}

/// Stands in for what `ConnectorTransport` records.
pub struct FakeConnection {
    error: Mutex<Option<ConnectError>>,
    route: Mutex<Route>,
    seen: Mutex<Option<Route>>,
    policies: Mutex<Vec<RelayPolicy>>,
    network_changes: Mutex<usize>,
}

impl Default for FakeConnection {
    fn default() -> Self {
        FakeConnection {
            error: Mutex::default(),
            route: Mutex::new(Route::LanIp),
            seen: Mutex::default(),
            policies: Mutex::default(),
            network_changes: Mutex::default(),
        }
    }
}

impl FakeConnection {
    pub fn record(&self, error: Option<ConnectError>) {
        *self.error.lock().unwrap() = error;
    }

    /// The route the next requests use.
    pub fn use_route(&self, route: Route) {
        *self.route.lock().unwrap() = route;
    }

    fn request_sent(&self) {
        *self.seen.lock().unwrap() = Some(*self.route.lock().unwrap());
    }

    pub fn policies(&self) -> Vec<RelayPolicy> {
        self.policies.lock().unwrap().clone()
    }

    pub fn network_changes(&self) -> usize {
        *self.network_changes.lock().unwrap()
    }
}

impl ConnectionState for FakeConnection {
    fn last_error(&self) -> Option<ConnectError> {
        self.error.lock().unwrap().clone()
    }

    fn clear_route(&self) {
        *self.seen.lock().unwrap() = None;
    }

    fn via_relay(&self) -> bool {
        *self.seen.lock().unwrap() == Some(Route::Relay)
    }

    fn set_relay_policy(&self, policy: RelayPolicy) {
        self.policies.lock().unwrap().push(policy);
    }

    fn network_changed(&self) {
        *self.network_changes.lock().unwrap() += 1;
    }
}

/// Records every progress update.
#[derive(Default)]
pub struct RecordingSink {
    updates: Mutex<Vec<(u64, u64)>>,
}

impl RecordingSink {
    pub fn updates(&self) -> Vec<(u64, u64)> {
        self.updates.lock().unwrap().clone()
    }
}

impl ProgressSink for RecordingSink {
    fn update(&self, done: u64, total: u64) {
        self.updates.lock().unwrap().push((done, total));
    }
}
