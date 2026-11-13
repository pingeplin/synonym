//! S58–S68: a write with an `ExpiryDoubt` reads the witness before the one re-login
//! (spec 2611.0004 "重新登入之前先問"). Every test checks the order of the requests.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use drive_model::{Capabilities, DriveError, DriveWrite, ExpiryDoubt, FileId, Item};
use syno_drive::DriveClient;

use crate::mock_nas::{AUTH, FILES, Recorded};
use crate::support::{Env, MIB, MemJournal, TestProgress, chunked, env, pattern};

const MTIME: i64 = 1_600_000_000;
const UPLOAD_LIMIT: Duration = Duration::from_secs(10);

/// Explains the code when the witness lacks the capability that `granted` reads.
struct Doubt {
    witness: FileId,
    granted: fn(&Capabilities) -> bool,
    asked: AtomicUsize,
}

impl Doubt {
    fn can_write(witness: &str) -> Self {
        Doubt { witness: witness.into(), granted: |c| c.can_write, asked: AtomicUsize::new(0) }
    }

    fn can_rename(witness: &str) -> Self {
        Doubt { witness: witness.into(), granted: |c| c.can_rename, asked: AtomicUsize::new(0) }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl ExpiryDoubt for Doubt {
    fn witness(&self) -> &FileId {
        &self.witness
    }

    fn explains(&self, witness: &Item) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst);
        !(self.granted)(&witness.capabilities)
    }
}

fn label(request: &Recorded) -> &str {
    if request.is(AUTH, "login") {
        "login"
    } else if request.is_upload_query() {
        "q"
    } else if request.is_upload_data() {
        "d"
    } else {
        &request.method
    }
}

/// The requests the mock received from request `from` on, in order.
fn order(env: &Env, from: usize) -> String {
    env.nas.requests()[from..].iter().map(label).collect::<Vec<_>>().join(" ")
}

fn files_1002(method: &str) -> DriveError {
    DriveError::Api { code: 1002, api: FILES.into(), method: method.into() }
}

/// A client that is logged in, and the number of requests the mock has seen so far.
async fn connected(env: &Env) -> (DriveClient, usize) {
    let client = env.client_with(chunked(MIB)).await;
    let seen = env.nas.requests().len();
    (client, seen)
}

fn read_only_folder(env: &Env) -> String {
    let folder = env.nas.add_folder(&env.nas.my_drive(), "R");
    env.nas.state().tree.deny(&folder, "can_write");
    folder
}

fn writable_folder(env: &Env) -> String {
    env.nas.add_folder(&env.nas.my_drive(), "W")
}

/// Uploads 3 MiB in 1 MiB slices (`q d q d q d`) into `folder`.
async fn upload_three_slices(
    env: &Env,
    client: &DriveClient,
    folder: &str,
    journal: &MemJournal,
    doubt: Option<&dyn ExpiryDoubt>,
) -> Result<Item, DriveError> {
    let request = env.upload_request(folder, "f.bin", &pattern(3 * MIB, 10), MTIME);
    let progress = TestProgress::default();
    let upload = client.upload(request, journal, &progress, doubt);
    tokio::time::timeout(UPLOAD_LIMIT, upload).await.expect("the upload ends: it logs in again at most once")
}

fn data_requests(env: &Env) -> usize {
    env.nas.requests_to(FILES, "upload").iter().filter(|r| r.is_upload_data()).count()
}

#[tokio::test]
async fn s58_an_explained_code_is_returned_without_a_login_or_a_resend() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let doubt = Doubt::can_write(&folder);
    let (client, seen) = connected(&env).await;

    let created = client.create_folder(&FileId::from(folder.as_str()), "dir", Some(&doubt)).await;

    assert_eq!(created, Err(files_1002("create")));
    assert_eq!(order(&env, seen), "create get");
    assert_eq!(doubt.asked(), 1);
    let get = &env.nas.requests_to(FILES, "get")[0];
    assert_eq!(get.param("path"), format!("\"id:{folder}\""));
    assert_eq!(get.param("_sid"), env.nas.requests_to(FILES, "create")[0].param("_sid"));
}

#[tokio::test]
async fn s59_an_expired_session_fails_the_witness_read_then_logs_in_once_and_resends() {
    let env = env().await;
    let folder = writable_folder(&env);
    let doubt = Doubt::can_write(&folder);
    let (client, seen) = connected(&env).await;
    env.nas.state().sessions.clear();

    let created = client.create_folder(&FileId::from(folder.as_str()), "dir", Some(&doubt)).await.unwrap();

    assert_eq!(order(&env, seen), "create get login create");
    assert_eq!(doubt.asked(), 0);
    assert_eq!(env.nas.child(&folder, "dir").as_deref(), Some(created.file_id.as_str()));
    assert_eq!(env.nas.state().tree.live_children(&folder).len(), 1);
}

#[tokio::test]
async fn s60_a_code_the_witness_does_not_explain_logs_in_once_and_resends_once() {
    let env = env().await;
    let folder = writable_folder(&env);
    let file = env.nas.add_file(&folder, "a.txt", vec![1], MTIME);
    let doubt = Doubt::can_rename(&file);
    let (client, seen) = connected(&env).await;

    let renamed = client.rename(&FileId::from(file.as_str()), "..", Some(&doubt)).await;

    assert_eq!(renamed, Err(files_1002("update")));
    assert_eq!(order(&env, seen), "update get login update");
    assert_eq!(doubt.asked(), 1);
}

#[tokio::test]
async fn s61_a_witness_the_nas_does_not_know_explains_nothing() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let doubt = Doubt::can_write("424242");
    let (client, seen) = connected(&env).await;

    let created = client.create_folder(&FileId::from(folder.as_str()), "dir", Some(&doubt)).await;

    assert_eq!(created, Err(files_1002("create")));
    assert_eq!(order(&env, seen), "create get login create");
    assert_eq!(doubt.asked(), 0);
}

#[tokio::test]
async fn s61_a_witness_in_the_recycle_bin_explains_nothing() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let witness = read_only_folder(&env);
    env.nas.state().tree.nodes.get_mut(&witness).unwrap().removed = true;
    let doubt = Doubt::can_write(&witness);
    let (client, seen) = connected(&env).await;

    let created = client.create_folder(&FileId::from(folder.as_str()), "dir", Some(&doubt)).await;

    assert_eq!(created, Err(files_1002("create")));
    assert_eq!(order(&env, seen), "create get login create");
    assert_eq!(doubt.asked(), 0);
}

#[tokio::test]
async fn s62_a_create_without_a_doubt_keeps_the_old_order() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let (client, seen) = connected(&env).await;

    let created = client.create_folder(&FileId::from(folder.as_str()), "dir", None).await;

    assert_eq!(created, Err(files_1002("create")));
    assert_eq!(order(&env, seen), "create login create");
}

#[tokio::test]
async fn s62_a_rename_without_a_doubt_keeps_the_old_order() {
    let env = env().await;
    let file = env.nas.add_file(&writable_folder(&env), "a.txt", vec![1], MTIME);
    let (client, seen) = connected(&env).await;

    let renamed = client.rename(&FileId::from(file.as_str()), "..", None).await;

    assert_eq!(renamed, Err(files_1002("update")));
    assert_eq!(order(&env, seen), "update login update");
}

#[tokio::test]
async fn s62_an_upload_without_a_doubt_keeps_the_old_order() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &MemJournal::default(), None).await;

    assert_eq!(uploaded, Err(files_1002("upload")));
    assert_eq!(order(&env, seen), "q d q d q d login q d");
}

#[tokio::test]
async fn s63_concurrent_expired_writes_with_a_doubt_share_one_login() {
    let env = env().await;
    let folder = writable_folder(&env);
    let doubt = Arc::new(Doubt::can_write(&folder));
    let client = Arc::new(connected(&env).await.0);
    env.nas.state().sessions.clear();

    let creates = ["a", "b", "c"].map(|name| {
        let (client, doubt, parent) = (client.clone(), doubt.clone(), FileId::from(folder.as_str()));
        tokio::spawn(async move { client.create_folder(&parent, name, Some(&*doubt)).await })
    });
    let results = futures_util::future::join_all(creates).await;

    for result in results {
        result.unwrap().unwrap();
    }
    assert_eq!(env.nas.state().logins.len(), 2);
    assert_eq!(env.nas.requests_to(FILES, "create").len(), 6);
    assert_eq!(env.nas.requests_to(FILES, "get").len(), 3);
    assert_eq!(env.nas.state().tree.live_children(&folder).len(), 3);
}

#[tokio::test]
async fn s64_an_upload_refused_at_the_last_slice_stops_there() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let doubt = Doubt::can_write(&folder);
    let journal = MemJournal::default();
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &journal, Some(&doubt)).await;

    assert_eq!(uploaded, Err(files_1002("upload")));
    assert_eq!(order(&env, seen), "q d q d q d get");
    assert_eq!(data_requests(&env), 3);
    assert_eq!(doubt.asked(), 1);
    assert!(journal.only_tmp_id().is_some());
    assert_eq!(env.nas.child(&folder, "f.bin"), None);
}

#[tokio::test]
async fn s65_an_upload_refused_at_the_first_query_sends_no_data() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let doubt = Doubt::can_write(&folder);
    env.nas.state().faults.refuse_uploads_from = Some(1);
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &MemJournal::default(), Some(&doubt)).await;

    assert_eq!(uploaded, Err(files_1002("upload")));
    assert_eq!(order(&env, seen), "q get");
    assert_eq!(data_requests(&env), 0);
}

#[tokio::test]
async fn s66_an_upload_refused_at_a_middle_slice_stops_there() {
    let env = env().await;
    let folder = read_only_folder(&env);
    let doubt = Doubt::can_write(&folder);
    env.nas.state().faults.refuse_uploads_from = Some(4);
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &MemJournal::default(), Some(&doubt)).await;

    assert_eq!(uploaded, Err(files_1002("upload")));
    assert_eq!(order(&env, seen), "q d q d get");
}

/// The request order of an upload into a writable folder whose session ends just before upload
/// request `request`.
async fn upload_with_a_doubt_and_the_session_ending_at(request: usize) -> String {
    let env = env().await;
    let folder = writable_folder(&env);
    let doubt = Doubt::can_write(&folder);
    env.nas.state().faults.expire_sessions_at_upload = Some(request);
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &MemJournal::default(), Some(&doubt)).await.unwrap();

    assert_eq!(env.nas.state().logins.len(), 2);
    assert_eq!(doubt.asked(), 0);
    assert!(env.nas.content(uploaded.file_id.as_str()) == pattern(3 * MIB, 10), "content changed by a resent slice");
    order(&env, seen)
}

#[tokio::test]
async fn s67_a_session_that_expires_at_an_upload_query_is_renewed_after_the_witness_read() {
    let order = upload_with_a_doubt_and_the_session_ending_at(3).await;

    assert_eq!(order, "q d q get login q d q d");
}

#[tokio::test]
async fn s67_a_session_that_expires_at_an_upload_slice_is_renewed_after_the_witness_read() {
    let order = upload_with_a_doubt_and_the_session_ending_at(4).await;

    assert_eq!(order, "q d q d get login q d q d");
}

#[tokio::test]
async fn s68_an_upload_code_the_witness_does_not_explain_logs_in_once() {
    let env = env().await;
    let folder = writable_folder(&env);
    let doubt = Doubt::can_write(&folder);
    env.nas.state().faults.refuse_uploads_from = Some(2);
    let (client, seen) = connected(&env).await;

    let uploaded = upload_three_slices(&env, &client, &folder, &MemJournal::default(), Some(&doubt)).await;

    assert_eq!(uploaded, Err(files_1002("upload")));
    assert_eq!(order(&env, seen), "q d get login q");
    assert_eq!(doubt.asked(), 1);
}
