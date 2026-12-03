//! Live scenarios "Deep change from another session is seen", "Manual web UI rename is seen" and
//! "Automatic web API rename is seen" of spec 2611.0005 against the dev NAS.
//! "Deep change from another session is seen": `cargo test -p sync-core --features live -- --ignored --test-threads=1`.
//! "Manual web UI rename is seen" also needs the `live-manual` feature; see `web_ui_rename_is_found_by_one_poll`.
//! Credentials: the `HM_TEST_*` variables, or a local mode-600 file named by `HM_TEST_ENV_FILE`.
//! Writes stay inside a fresh `/mydrive/hm-test-<16 hex>/`, deleted at the end; team folders are only read.
#![cfg(feature = "live")]

use std::collections::HashSet;
use std::future::Future;
#[cfg(feature = "live-manual")]
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use drive_model::{
    DriveError, DriveRead, DriveWrite, FileId, Item, Progress, UploadJournal, UploadRequest, View, ViewKind,
};
use secrecy::SecretString;
use sync_core::{Poller, StoreConfig, SyncStore};
use syno_connect::{Connector, ConnectorConfig, Endpoint, HttpsProber, HttpsServClient, Route, Target, TlsPolicy};
use syno_drive::{Channels, Credentials, DriveClient, DriveConfig, Session, SystemClock, Transport};

struct LiveEnv {
    base_url: url::Url,
    account: String,
    password: String,
    cert_sha256: [u8; 32],
}

impl LiveEnv {
    /// From the environment, or from the `KEY=VALUE` file named by `HM_TEST_ENV_FILE`.
    fn from_env() -> Self {
        let file: Vec<(String, String)> = std::env::var("HM_TEST_ENV_FILE")
            .map(|path| std::fs::read_to_string(path).expect("HM_TEST_ENV_FILE is not readable"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().trim_start_matches("export ").split_once('='))
            .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_matches(['"', '\'']).to_owned()))
            .collect();
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .or_else(|| file.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
                .unwrap_or_else(|| panic!("{name} is not set"))
        };
        let digits: String = var("HM_TEST_CERT_SHA256").chars().filter(|c| c.is_ascii_hexdigit()).collect();
        assert_eq!(digits.len(), 64, "HM_TEST_CERT_SHA256 must be 32 hex bytes");
        let mut cert_sha256 = [0u8; 32];
        for (i, byte) in cert_sha256.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).unwrap();
        }
        Self {
            base_url: url::Url::parse(&var("HM_TEST_BASE_URL")).expect("HM_TEST_BASE_URL is not a URL"),
            account: var("HM_TEST_ACCOUNT"),
            password: var("HM_TEST_PASSWORD"),
            cert_sha256,
        }
    }
}

/// HTTP clients from `syno-connect`, pinned to the leaf certificate's SHA-256.
struct PinnedTransport(Channels);

impl PinnedTransport {
    fn new(env: &LiveEnv) -> Self {
        let host = env.base_url.host_str().expect("no host").to_owned();
        let port = env.base_url.port_or_known_default().expect("no port");
        let connector = Connector::new(
            Target::Direct { host, port, trusted_sha256: Some(env.cert_sha256) },
            ConnectorConfig::default(),
            Arc::new(HttpsServClient::new(Vec::new())),
            Arc::new(HttpsProber::new(Vec::new())),
        );
        let endpoint = Endpoint {
            route: Route::Direct,
            base_url: env.base_url.clone(),
            tls: TlsPolicy::Pinned(vec![env.cert_sha256]),
            server_id: None,
        };
        Self(Channels {
            base_url: env.base_url.clone(),
            control: connector.control_client(&endpoint),
            transfer: connector.transfer_client(&endpoint),
        })
    }
}

#[async_trait]
impl Transport for PinnedTransport {
    async fn current(&self) -> Result<Channels, DriveError> {
        Ok(self.0.clone())
    }
    fn report_success(&self) {}
    fn report_failure(&self) {}
}

/// One login; every call to `connect` is a separate session of the same account.
async fn connect(env: &LiveEnv) -> Arc<DriveClient> {
    let credentials =
        Credentials { account: env.account.clone(), password: SecretString::from(env.password.clone()), device: None };
    let (session, _) = Session::connect(Arc::new(PinnedTransport::new(env)), credentials, None).await.expect("login");
    Arc::new(DriveClient::new(session, DriveConfig::default(), Arc::new(SystemClock)))
}

/// Lets the `Poller` and the test share session A.
struct Shared(Arc<DriveClient>);

#[async_trait]
impl DriveRead for Shared {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.0.list_views().await
    }
    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.0.list(folder).await
    }
    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.0.get(id).await
    }
}

struct Silent;

impl Progress for Silent {
    fn update(&self, _: u64, _: u64) {}
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

async fn upload(
    client: &DriveClient,
    journal: &dyn UploadJournal,
    dir: &Path,
    parent: &FileId,
    name: &str,
    body: &str,
) -> Item {
    let local_path = dir.join(format!("{name}-{}", rand_hex()));
    std::fs::write(&local_path, body).unwrap();
    let req = UploadRequest { local_path, parent: parent.clone(), name: name.into(), modified_time: now() };
    client.upload(req, journal, &Silent, None).await.expect("upload")
}

fn rand_hex() -> String {
    let bytes: [u8; 8] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn same_visible(a: &Item, b: &Item) -> bool {
    Item { change_id: 0, ..a.clone() } == Item { change_id: 0, ..b.clone() }
}

/// A test folder under My Drive plus sessions A and B. `body` runs in its own task, so the folder is
/// deleted and both sessions log out even when it panics.
async fn with_test_folder<F, Fut>(body: F)
where
    F: FnOnce(Arc<DriveClient>, Arc<DriveClient>, FileId, FileId, String) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let env = LiveEnv::from_env();
    let a = connect(&env).await;
    let b = connect(&env).await;
    let views = a.list_views().await.expect("list_views");
    let root = views.into_iter().find(|v| v.kind == ViewKind::MyDrive).expect("My Drive").root;
    let name = format!("hm-test-{}", rand_hex());
    let folder = a.create_folder(&root, &name, None).await.expect("create test folder").file_id;
    eprintln!("test folder /mydrive/{name}");

    let outcome = tokio::spawn(body(a.clone(), b.clone(), root.clone(), folder.clone(), name.clone())).await;

    let deleted = a.delete(&folder).await;
    let listed = a.list(&root).await;
    let logout_b = Arc::try_unwrap(b).ok().expect("session B still shared").logout().await;
    let logout_a = Arc::try_unwrap(a).ok().expect("session A still shared").logout().await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic.into_panic());
    }
    assert!(deleted.is_ok(), "cleanup delete failed: {deleted:?}");
    assert!(!listed.expect("list My Drive").iter().any(|i| i.name == name), "test folder left behind");
    assert!(logout_a.is_ok() && logout_b.is_ok(), "logout failed: {logout_a:?} {logout_b:?}");
}

/// Session A's sync state over `<test folder>/1/2/3/4/5/`, with `files` uploaded into level 5. My Drive's
/// root and every level are enumerated, then one poll brings the store up to date (spec: "已同步").
struct Synced {
    dir: tempfile::TempDir,
    poller: Poller<Shared>,
    ext: SyncStore,
    levels: Vec<FileId>,
    files: Vec<FileId>,
}

async fn synced_tree(a: &Arc<DriveClient>, root: &FileId, folder: &FileId, files: &[(&str, &str)]) -> Synced {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sync.db");
    let poller = Poller::new(SyncStore::open(&db, StoreConfig::default()).unwrap(), Shared(a.clone()));
    let ext = SyncStore::open(&db, StoreConfig::default()).unwrap();
    let mut levels = vec![folder.clone()];
    for n in 1..=5 {
        let next = a.create_folder(levels.last().unwrap(), &n.to_string(), None).await.expect("create level");
        levels.push(next.file_id);
    }
    let mut ids = Vec::new();
    for (name, body) in files {
        ids.push(upload(a, &ext, dir.path(), &levels[5], name, body).await.file_id);
    }
    poller.poll_once().await.expect("first poll");
    ext.record_enumeration(root, &a.list(root).await.unwrap()).unwrap();
    for level in &levels {
        ext.record_enumeration(level, &a.list(level).await.unwrap()).unwrap();
    }
    let synced = poller.poll_once().await.expect("poll after enumeration");
    eprintln!("poll after enumeration: {synced:?}");
    Synced { dir, poller, ext, levels, files: ids }
}

/// "Deep change from another session is seen": changes made by another session five levels deep reach the store in one poll.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "live NAS"]
async fn deep_changes_from_another_session_are_found_by_one_poll() {
    with_test_folder(|a, b, root, folder, _name| async move {
        let s = synced_tree(&a, &root, &folder, &[("m", "m-v1"), ("d", "d-v1"), ("s", "s-v1")]).await;
        let (m, d, sibling) = (s.files[0].clone(), s.files[1].clone(), s.files[2].clone());
        let deepest = s.levels[5].clone();
        let baseline = 1 + a.list_views().await.unwrap().len() as u32;
        let before = s.ext.current_anchor().unwrap();
        let m_before = b.get(&m).await.unwrap().change_id;
        let s_before = b.get(&sibling).await.unwrap().change_id;

        let n = upload(&b, &s.ext, s.dir.path(), &deepest, "n", "n-from-b").await.file_id;
        let m_new = upload(&b, &s.ext, s.dir.path(), &deepest, "m", "m-v2-from-b").await;
        assert_eq!(m_new.file_id, m, "a new version keeps file_id (design assumption #5)");
        let outcome = b.delete(&d).await.expect("delete d");
        eprintln!("delete d by B: {outcome:?}");
        let m_after = b.get(&m).await.unwrap().change_id;
        let s_after = b.get(&sibling).await.unwrap().change_id;
        eprintln!("A4 observation: m change_id {m_before} -> {m_after}; s change_id {s_before} -> {s_after}");

        let report = s.poller.poll_once().await.expect("poll after B's changes");
        eprintln!("poll after B's changes: {report:?}");
        assert!(report.failed_views.is_empty(), "{report:?}");

        let changes = s.ext.changes_since(before).unwrap();
        let tree: HashSet<FileId> = s.levels.iter().chain(&s.files).cloned().chain([n.clone()]).collect();
        let mut updated: Vec<FileId> = changes
            .updated
            .iter()
            .filter(|i| tree.contains(&i.file_id) || tree.contains(&i.parent_id))
            .map(|i| i.file_id.clone())
            .collect();
        updated.sort();
        let deleted: Vec<&FileId> = changes.deleted.iter().filter(|id| tree.contains(*id)).collect();
        let outside = changes.updated.len() + changes.deleted.len() - updated.len() - deleted.len();
        eprintln!("changes outside the test folder: {outside}");
        let mut expected = vec![n.clone(), m.clone()];
        expected.sort();
        assert_eq!(updated, expected, "updated inside the test folder");
        assert_eq!(deleted, vec![&d], "deleted inside the test folder");

        let next = s.poller.poll_once().await.expect("next poll");
        eprintln!("next poll: {next:?}");
        assert_eq!(next.requests, baseline, "store did not catch up");

        let listed = a.list(&deepest).await.unwrap();
        assert!(listed.iter().all(|i| i.file_id != d), "A7: deleted item still listed");

        let listed_m = listed.iter().find(|i| i.file_id == m).unwrap();
        let got_m = a.get(&m).await.unwrap();
        assert!(same_visible(listed_m, &got_m), "A1 file: list {listed_m:?} get {got_m:?}");
        let listed_4 = a.list(&s.levels[3]).await.unwrap().into_iter().find(|i| i.file_id == s.levels[4]).unwrap();
        let got_4 = a.get(&s.levels[4]).await.unwrap();
        assert!(same_visible(&listed_4, &got_4), "A1 folder: list {listed_4:?} get {got_4:?}");
        eprintln!(
            "A1 change_id: m list {} get {}; folder 4 list {} get {}",
            listed_m.change_id, got_m.change_id, listed_4.change_id, got_4.change_id
        );
    })
    .await;
}

const OLD_NAME: &str = "rename-me.txt";
const NEW_NAME: &str = "renamed-in-web-ui.txt";

/// What the NAS shows through session B after a rename that session A did not make.
struct RenameSeen {
    name: String,
    root_before: u64,
    root_after: u64,
}

/// Waits up to 30 s until session B sees the file renamed, then reads My Drive's root `change_id`.
async fn rename_seen_by(b: &DriveClient, root: &FileId, file: &FileId, root_before: u64) -> RenameSeen {
    let mut name = String::new();
    for _ in 0..30 {
        name = b.get(file).await.expect("get the renamed file").name;
        if name != OLD_NAME {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    let root_after = b.get(root).await.expect("get My Drive's root").change_id;
    RenameSeen { name, root_before, root_after }
}

/// Polls once after a rename and checks, in order: the rename reached the file, the NAS raised the
/// root's `change_id`, and `sync-core` sent the renamed file. Each failure names its cause.
async fn assert_rename_found(s: &Synced, seen: RenameSeen, file: &FileId, before: sync_core::Anchor) {
    eprintln!(
        "NAS through session B: file name {:?}; My Drive root change_id {} -> {}",
        seen.name, seen.root_before, seen.root_after
    );
    assert_eq!(seen.name, NEW_NAME, "the rename did not reach this file of the test account");
    assert_ne!(seen.root_after, seen.root_before, "the NAS did not raise the root change_id (Key assumption)");
    let report = s.poller.poll_once().await.expect("poll after the rename");
    let changes = s.ext.changes_since(before).unwrap();
    let updated: Vec<_> = changes.updated.iter().map(|i| (i.file_id.to_string(), i.name.clone())).collect();
    eprintln!("poll: {report:?}\nupdated: {updated:?}\ndeleted: {:?}", changes.deleted);
    let sent = changes.updated.iter().find(|i| &i.file_id == file).expect("sync-core did not send the renamed file");
    assert_eq!(sent.name, NEW_NAME);
    assert!(changes.deleted.is_empty(), "a rename must not be sent as a delete");
}

/// "Automatic web API rename is seen": a session that logs in after setup renames a file 5 levels deep with
/// `Files update` v2 `path="id:…"`, the call the Drive web UI sends (docs/research/web-ui-change-id.md §1).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "live NAS"]
async fn auto_rename_by_a_new_session_is_found_by_one_poll() {
    with_test_folder(|a, b, root, folder, _name| async move {
        let s = synced_tree(&a, &root, &folder, &[(OLD_NAME, "x")]).await;
        let file = s.files[0].clone();
        let before = s.ext.current_anchor().unwrap();
        let root_before = b.get(&root).await.unwrap().change_id;

        let c = connect(&LiveEnv::from_env()).await;
        let renamed = c.rename(&file, NEW_NAME, None).await;
        let logout_c = Arc::try_unwrap(c).ok().expect("session C still shared").logout().await;
        renamed.expect("rename by session C");
        assert!(logout_c.is_ok(), "logout of session C failed: {logout_c:?}");

        let seen = rename_seen_by(&b, &root, &file, root_before).await;
        assert_rename_found(&s, seen, &file, before).await;
    })
    .await;
}

/// Written straight to stderr: libtest does not capture it, so it shows without `--nocapture`.
#[cfg(feature = "live-manual")]
fn tell(text: &str) {
    let mut err = std::io::stderr();
    err.write_all(text.as_bytes()).unwrap();
    err.flush().unwrap();
}

/// "Manual web UI rename is seen": a rename in the Drive web UI is found by one poll. Same flow and checks as
/// `auto_rename_by_a_new_session_is_found_by_one_poll`; a person does the rename. Built only with
/// the `live-manual` feature:
/// `cargo test -p sync-core --features live-manual --test live -- --ignored --test-threads=1 web_ui_rename`.
#[cfg(feature = "live-manual")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "live NAS, manual"]
async fn web_ui_rename_is_found_by_one_poll() {
    with_test_folder(|a, b, root, folder, name| async move {
        let s = synced_tree(&a, &root, &folder, &[(OLD_NAME, "x")]).await;
        let file = s.files[0].clone();
        let before = s.ext.current_anchor().unwrap();
        let root_before = b.get(&root).await.unwrap().change_id;
        tell(&format!(
            "\n=== Manual web UI rename is seen: manual step in the Synology Drive web UI ===\n\
             1. Sign in to the Synology Drive web UI (not File Station) with the test account (HM_TEST_ACCOUNT).\n\
             2. Open My Drive > {name} > 1 > 2 > 3 > 4 > 5.\n\
             3. Rename the file \"{OLD_NAME}\" to \"{NEW_NAME}\". Change nothing else.\n\
             4. Come back to this terminal and press Enter.\n\
             The test then checks the rename through the API, polls once, prints the result, and deletes /mydrive/{name}.\n"
        ));
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();

        let seen = rename_seen_by(&b, &root, &file, root_before).await;
        tell(&format!("file name {:?}; root change_id {} -> {}\n", seen.name, seen.root_before, seen.root_after));
        assert_rename_found(&s, seen, &file, before).await;
    })
    .await;
}
