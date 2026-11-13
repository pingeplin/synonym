//! Test doubles for `Core<D>` (spec 2611.0006, "Fake 的規則").

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use drive_model::{
    DriveError, DriveQuota, DriveRead, DriveWrite, ExpiryDoubt, FileId, Item, Progress, Quota, TaskError, TaskOutcome,
    TaskTarget, UploadJournal, UploadKey, UploadRequest, View,
};
use sync_core::testing::FakeDrive;
use syno_connect::{ConnectError, RelayPolicy, Route};
use syno_drive::{Credentials, DeviceToken};
use tokio::sync::{Notify, watch};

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
    Quota,
}

/// What the fake did, in order: a request of a method, or the re-login of its session layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Request(Method),
    Relogin,
}

/// The code `syno-drive` takes for a logged-out session and answers with one re-login.
fn is_logged_out_code(error: &DriveError) -> bool {
    matches!(error, DriveError::Api { code: 1002, api, .. } if api == "SYNO.SynologyDrive.Files")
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

const WAIT_LIMIT: Duration = Duration::from_secs(5);

/// What the fake saw of `list`, per folder. "Started" counts every call; a call whose future
/// was dropped before it returned is neither running nor completed.
#[derive(Debug, Clone, Default)]
pub struct ListCounts {
    pub running: usize,
    pub max_running: usize,
    running_in: HashMap<FileId, usize>,
    started: HashMap<FileId, usize>,
    completed: HashMap<FileId, usize>,
}

impl ListCounts {
    pub fn is_running(&self, folder: &FileId) -> bool {
        self.running_in.get(folder).is_some_and(|n| *n > 0)
    }

    pub fn started(&self, folder: &FileId) -> usize {
        self.started.get(folder).copied().unwrap_or(0)
    }

    pub fn completed(&self, folder: &FileId) -> usize {
        self.completed.get(folder).copied().unwrap_or(0)
    }
}

/// One `list` call from its start until it returns or its future is dropped.
struct RunningList {
    counts: Arc<watch::Sender<ListCounts>>,
    folder: FileId,
}

impl RunningList {
    fn start(counts: &Arc<watch::Sender<ListCounts>>, folder: &FileId) -> Self {
        counts.send_modify(|c| {
            c.running += 1;
            c.max_running = c.max_running.max(c.running);
            *c.running_in.entry(folder.clone()).or_default() += 1;
            *c.started.entry(folder.clone()).or_default() += 1;
        });
        RunningList { counts: counts.clone(), folder: folder.clone() }
    }

    fn complete(self) {
        self.counts.send_modify(|c| *c.completed.entry(self.folder.clone()).or_default() += 1);
    }
}

impl Drop for RunningList {
    fn drop(&mut self) {
        self.counts.send_modify(|c| {
            c.running -= 1;
            *c.running_in.entry(self.folder.clone()).or_default() -= 1;
        });
    }
}

/// Makes `list` of one folder wait. Releasing it also removes it.
struct ListHold {
    released: Arc<watch::Sender<bool>>,
    only_next: bool,
    used: bool,
}

#[derive(Default)]
struct WriteState {
    calls: HashMap<Method, usize>,
    steps: Vec<Step>,
    answers: HashMap<Method, VecDeque<Option<DriveError>>>,
    holds: HashMap<Method, Arc<Notify>>,
    list_failures: HashMap<FileId, DriveError>,
    list_holds: HashMap<FileId, ListHold>,
    outcomes: HashMap<Method, Outcome>,
    contents: HashMap<FileId, Vec<u8>>,
    partial_download: Option<usize>,
    connection: Option<Arc<FakeConnection>>,
    quota: Option<Quota>,
}

/// `DriveWrite` over `sync_core::testing::FakeDrive` (orphan rule: a newtype, not an impl on `FakeDrive`).
/// Clones share one state.
#[derive(Clone)]
pub struct FakeWrite {
    pub drive: FakeDrive,
    state: Arc<Mutex<WriteState>>,
    lists: Arc<watch::Sender<ListCounts>>,
}

impl FakeWrite {
    pub fn new() -> Self {
        FakeWrite { drive: FakeDrive::new(), state: Arc::default(), lists: Arc::default() }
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

    /// What `quota` returns; `None` until set.
    pub fn set_quota(&self, quota: Option<Quota>) {
        self.state().quota = quota;
    }

    /// The next request of `method` that has no queued answer yet gets `error`.
    pub fn fail_next(&self, method: Method, error: DriveError) {
        self.state().answers.entry(method).or_default().push_back(Some(error));
    }

    /// The next request of `method` that has no queued answer yet succeeds; for an error after it.
    pub fn pass_next(&self, method: Method) {
        self.state().answers.entry(method).or_default().push_back(None);
    }

    /// `error` for the next request of `method` and for its resend after the re-login.
    pub fn keep_failing(&self, method: Method, error: DriveError) {
        self.fail_next(method, error.clone());
        self.fail_next(method, error);
    }

    /// The next call of `method` waits until the returned `Notify` is notified.
    pub fn hold_next(&self, method: Method) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        self.state().holds.insert(method, notify.clone());
        notify
    }

    /// Every `list(folder)` fails with `error` until `stop_failing_lists_of`.
    pub fn fail_lists_of(&self, folder: &FileId, error: DriveError) {
        self.state().list_failures.insert(folder.clone(), error);
    }

    pub fn stop_failing_lists_of(&self, folder: &FileId) {
        self.state().list_failures.remove(folder);
    }

    /// Every `list(folder)` reads the children when it starts and returns them only after
    /// `release_lists_of`.
    pub fn hold_lists_of(&self, folder: &FileId) {
        self.hold(folder, false);
    }

    /// Like `hold_lists_of`, for the next `list(folder)` only.
    pub fn hold_next_list_of(&self, folder: &FileId) {
        self.hold(folder, true);
    }

    fn hold(&self, folder: &FileId, only_next: bool) {
        self.state().list_holds.insert(folder.clone(), ListHold { released: Arc::default(), only_next, used: false });
    }

    /// The waiting `list(folder)` calls return now, and later calls do not wait.
    pub fn release_lists_of(&self, folder: &FileId) {
        if let Some(hold) = self.state().list_holds.remove(folder) {
            hold.released.send_replace(true);
        }
    }

    pub fn list_counts(&self) -> ListCounts {
        self.lists.borrow().clone()
    }

    /// Returns when the `list` counts meet `condition`, so a test never depends on timing.
    pub async fn wait_for_lists(&self, condition: impl FnMut(&ListCounts) -> bool) {
        let mut counts = self.lists.subscribe();
        let met = tokio::time::timeout(WAIT_LIMIT, counts.wait_for(condition)).await.is_ok();
        assert!(met, "the list counts never met the condition: {:?}", self.list_counts());
    }

    fn list_hold(&self, folder: &FileId) -> Option<Arc<watch::Sender<bool>>> {
        let mut s = self.state();
        let hold = s.list_holds.get_mut(folder).filter(|h| !(h.only_next && h.used))?;
        hold.used = true;
        Some(hold.released.clone())
    }

    /// The per-folder controls, after the per-method ones of `enter`.
    async fn list_when_released(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.enter(Method::List, None).await?;
        if let Some(error) = self.state().list_failures.get(folder).cloned() {
            return Err(error);
        }
        let listed = self.drive.list(folder).await;
        if let Some(released) = self.list_hold(folder) {
            let mut released = released.subscribe();
            let _ = released.wait_for(|released| *released).await;
        }
        listed
    }

    pub fn next_outcome(&self, method: Method, outcome: Outcome) {
        self.state().outcomes.insert(method, outcome);
    }

    /// The next `download` writes this many bytes to `dest` before it waits or fails.
    pub fn partial_download(&self, bytes: usize) {
        self.state().partial_download = Some(bytes);
    }

    /// The requests of `method`, resends included.
    pub fn calls(&self, method: Method) -> usize {
        self.state().calls.get(&method).copied().unwrap_or(0)
    }

    pub fn steps(&self) -> Vec<Step> {
        self.state().steps.clone()
    }

    pub fn relogins(&self) -> usize {
        self.steps().iter().filter(|step| **step == Step::Relogin).count()
    }

    pub fn total_calls(&self) -> usize {
        self.state().calls.values().sum()
    }

    /// One call, as the session layer of `DriveClient` sends it: a request that is answered as
    /// logged out is resent once after a re-login, unless the `doubt` explains the code first.
    async fn enter(&self, method: Method, doubt: Option<&dyn ExpiryDoubt>) -> Result<(), DriveError> {
        let logged_out = match self.request(method).await {
            Err(error) if is_logged_out_code(&error) => error,
            answer => return answer,
        };
        if let Some(doubt) = doubt
            && self.explained(doubt).await
        {
            return Err(logged_out);
        }
        self.state().steps.push(Step::Relogin);
        self.request(method).await
    }

    /// One `get` request of the witness, never resent; a read that fails explains nothing.
    async fn explained(&self, doubt: &dyn ExpiryDoubt) -> bool {
        let read = match self.request(Method::Get).await {
            Ok(()) => self.drive.get(doubt.witness()).await,
            Err(error) => Err(error),
        };
        read.is_ok_and(|witness| doubt.explains(&witness))
    }

    /// Records the request, waits when held, then fails when an error is queued.
    async fn request(&self, method: Method) -> Result<(), DriveError> {
        let (hold, connection) = {
            let mut s = self.state();
            *s.calls.entry(method).or_default() += 1;
            s.steps.push(Step::Request(method));
            (s.holds.remove(&method), s.connection.clone())
        };
        if let Some(connection) = connection {
            connection.request_sent();
        }
        if let Some(hold) = hold {
            hold.notified().await;
        }
        match self.state().answers.get_mut(&method).and_then(VecDeque::pop_front).flatten() {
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
        self.enter(Method::ListViews, None).await?;
        self.drive.list_views().await
    }

    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        let running = RunningList::start(&self.lists, folder);
        let result = self.list_when_released(folder).await;
        running.complete();
        result
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.enter(Method::Get, None).await?;
        self.drive.get(id).await
    }
}

#[async_trait]
impl DriveQuota for FakeWrite {
    async fn quota(&self) -> Result<Option<Quota>, DriveError> {
        self.enter(Method::Quota, None).await?;
        Ok(self.state().quota)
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
        self.enter(Method::Download, None).await?;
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
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError> {
        let content = std::fs::read(&req.local_path).map_err(|e| DriveError::LocalIo(e.to_string()))?;
        let key = UploadKey {
            parent: req.parent.clone(),
            name: req.name.clone(),
            size: content.len() as u64,
            modified_time: req.modified_time,
        };
        journal.save(&key, "tmp-1")?;
        self.enter(Method::Upload, doubt).await?;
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

    async fn create_folder(
        &self,
        parent: &FileId,
        name: &str,
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError> {
        self.enter(Method::CreateFolder, doubt).await?;
        let id = self.drive.create_folder(parent, name);
        self.item(&id)
    }

    async fn rename(&self, id: &FileId, name: &str, doubt: Option<&dyn ExpiryDoubt>) -> Result<Item, DriveError> {
        self.enter(Method::Rename, doubt).await?;
        self.item(id)?;
        self.drive.rename(id, name);
        self.item(id)
    }

    /// A name clash in the destination renames the moved item (`autorename`).
    async fn move_to(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError> {
        self.enter(Method::MoveTo, None).await?;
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
        self.enter(Method::Delete, None).await?;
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
    lists_running_at_logout: Vec<usize>,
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

    /// For each logout, how many `list` calls were running when it was called.
    pub fn lists_running_at_logout(&self) -> Vec<usize> {
        self.state().lists_running_at_logout.clone()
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
            s.lists_running_at_logout.push(self.drive.list_counts().running);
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

    fn route(&self) -> Option<Route> {
        *self.seen.lock().unwrap()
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
