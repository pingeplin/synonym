use std::sync::Arc;
use std::time::{Duration, Instant};

use drive_model::{DriveError, DriveRead, DriveWrite, FileId, UploadKey};
use syno_drive::DriveConfig;

use crate::mock_nas::{FILES, Recorded, UploadDrop};
use crate::support::{Env, KIB, MIB, MemJournal, TestProgress, chunked, env, pattern};

const MTIME: i64 = 1_600_000_000;

fn uploads(env: &Env) -> Vec<Recorded> {
    env.nas.requests_to(FILES, "upload")
}

fn key(parent: &str, name: &str, size: usize, modified_time: i64) -> UploadKey {
    UploadKey { parent: parent.into(), name: name.into(), size: size as u64, modified_time }
}

fn data_bytes(requests: &[Recorded]) -> usize {
    requests.iter().filter(|r| r.is_upload_data()).map(|r| r.file_len.unwrap_or(0)).sum()
}

fn drop_at(data_request: usize, after_bytes: usize) -> UploadDrop {
    UploadDrop { data_request, after_bytes, lock: Duration::from_secs(600) }
}

#[tokio::test]
async fn s7_small_upload_uses_one_slice_request() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(10 * KIB, 1);
    let client = env.client().await;
    let journal = MemJournal::default();

    let item = client
        .upload(env.upload_request(&root, "small.bin", &content, MTIME), &journal, &TestProgress::default(), None)
        .await
        .unwrap();

    let data: Vec<Recorded> = uploads(&env).into_iter().filter(Recorded::is_upload_data).collect();
    assert_eq!(data.len(), 1);
    let request = &data[0];
    assert_eq!(request.header("x-type-name"), "SLICEUPLOAD");
    assert_eq!(request.header("x-file-chunk-end"), "true");
    assert_eq!(request.param("path"), format!("id:{root}/small.bin"));
    assert_eq!(request.param("type"), "file");
    assert_eq!(request.param("conflict_action"), "version");
    assert!(request.url.contains(&format!("modified_time={MTIME}")));
    let stored = env.nas.child(&root, "small.bin").unwrap();
    assert!(env.nas.content(&stored) == content);
    assert_eq!(item.file_id.as_str(), stored);
    assert_eq!(item.modified_time, MTIME);
    assert_eq!(journal.only_tmp_id(), None);
}

#[tokio::test]
async fn s8_chunks_are_sent_in_order_with_a_query_before_each() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(3 * MIB + MIB / 2, 2);
    let client = env.client_with(chunked(MIB)).await;

    client
        .upload(
            env.upload_request(&root, "multi.bin", &content, MTIME),
            &MemJournal::default(),
            &TestProgress::default(),
            None,
        )
        .await
        .unwrap();

    let requests = uploads(&env);
    let data: Vec<&Recorded> = requests.iter().filter(|r| r.is_upload_data()).collect();
    assert_eq!(data.len(), 4);
    let ends: Vec<&str> = data.iter().map(|r| r.header("x-file-chunk-end")).collect();
    assert_eq!(ends, ["false", "false", "false", "true"]);
    for pair in requests.windows(2).filter(|w| w[1].is_upload_data()) {
        assert!(pair[0].is_upload_query(), "a data request was not preceded by a query");
        assert_eq!(pair[0].header("x-tmp-file"), pair[1].header("x-tmp-file"));
    }
    assert!(requests.iter().all(|r| r.header("x-tmp-file") == requests[0].header("x-tmp-file")));
    assert!(env.nas.content(&env.nas.child(&root, "multi.bin").unwrap()) == content);
}

#[tokio::test]
async fn s15_interrupted_upload_resumes_after_the_lock_with_the_same_tmp_id() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(3 * MIB + MIB / 2, 3);
    let journal = MemJournal::default();
    {
        let mut s = env.nas.state();
        s.faults.upload_drop = Some(drop_at(2, 300 * KIB));
        s.faults.clock_per_chunk = Some(Duration::from_secs(1));
    }
    let first = env.client_with(chunked(MIB)).await;

    let broken = first
        .upload(env.upload_request(&root, "f.bin", &content, MTIME), &journal, &TestProgress::default(), None)
        .await;
    let tmp_id = journal.only_tmp_id().expect("tmp_id kept after the break");
    let before = uploads(&env).len();
    let fresh = env.client_with(chunked(MIB)).await;
    let started = env.clock.elapsed();
    fresh
        .upload(env.upload_request(&root, "f.bin", &content, MTIME), &journal, &TestProgress::default(), None)
        .await
        .unwrap();

    assert!(matches!(broken, Err(DriveError::Network(_))), "{broken:?}");
    let second = &uploads(&env)[before..];
    assert!(second.iter().all(|r| r.header("x-tmp-file") == tmp_id));
    assert!(env.clock.elapsed() - started >= Duration::from_secs(600), "the client did not wait for the lock");
    assert_eq!(data_bytes(second), content.len() - (MIB + 300 * KIB));
    assert!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()) == content);
    assert_eq!(journal.only_tmp_id(), None);
}

async fn interrupted_then_retried(
    env: &Env,
    drop_request: usize,
    cfg: DriveConfig,
    pause_during_lock: bool,
) -> (MemJournal, String, Vec<Recorded>) {
    let root = env.nas.my_drive();
    let content = pattern(10 * MIB, 4);
    let journal = MemJournal::default();
    {
        let mut s = env.nas.state();
        s.faults.clock_per_chunk = Some(Duration::from_secs(100));
        s.faults.upload_drop = Some(drop_at(drop_request, 512 * KIB));
    }
    let client = Arc::new(env.client_with(cfg).await);
    let broken = client
        .upload(env.upload_request(&root, "f.bin", &content, MTIME), &journal, &TestProgress::default(), None)
        .await;
    assert!(matches!(broken, Err(DriveError::Network(_))), "{broken:?}");
    let old_tmp = journal.only_tmp_id().unwrap();
    let before = uploads(env).len();

    if pause_during_lock {
        env.clock.pause_sleeps();
    }
    let uploader = client.clone();
    let req = env.upload_request(&root, "f.bin", &content, MTIME);
    let journal = Arc::new(journal);
    let j = journal.clone();
    let retry = tokio::spawn(async move { uploader.upload(req, &*j, &TestProgress::default(), None).await });
    if pause_during_lock {
        let deadline = Instant::now() + Duration::from_secs(5);
        while env.clock.sleep_count() == 0 {
            assert!(Instant::now() < deadline, "the upload never waited");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let listed = tokio::time::timeout(Duration::from_secs(1), client.list(&FileId::from(root.clone()))).await;
        assert!(matches!(listed, Ok(Ok(_))), "list during the 1054 wait: {listed:?}");
        env.clock.resume_sleeps();
    }
    retry.await.unwrap().unwrap();
    assert!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()) == content);
    let journal = Arc::try_unwrap(journal).ok().unwrap();
    (journal, old_tmp, uploads(env)[before..].to_vec())
}

#[tokio::test]
async fn s16_waits_with_backoff_when_resending_is_slower_than_the_lock() {
    let env = env().await;

    let (journal, old_tmp, second) = interrupted_then_retried(&env, 9, chunked(MIB), true).await;

    let queries_while_locked: Vec<Duration> = second.iter().take_while(|r| r.is_upload_query()).map(|r| r.at).collect();
    let relative: Vec<u64> = queries_while_locked.iter().map(|t| (*t - queries_while_locked[0]).as_secs()).collect();
    assert_eq!(relative, [0, 5, 15, 35, 75, 135, 195, 255, 315, 375, 435, 495, 555, 615]);
    assert!(second.iter().all(|r| r.header("x-tmp-file") == old_tmp));
    assert_eq!(journal.saved.lock().unwrap().len(), 1);
    assert_eq!(data_bytes(&second), 10 * MIB - 8 * MIB - 512 * KIB);
}

#[tokio::test]
async fn s17_restarts_with_a_new_tmp_id_when_resending_is_faster() {
    let env = env().await;

    let (journal, old_tmp, second) = interrupted_then_retried(&env, 3, chunked(MIB), false).await;

    assert_eq!(second[0].header("x-tmp-file"), old_tmp);
    let new_tmp = second[1].header("x-tmp-file").to_owned();
    assert_ne!(new_tmp, old_tmp);
    assert!(second[1..].iter().all(|r| r.header("x-tmp-file") == new_tmp));
    assert_eq!(journal.saved.lock().unwrap().last(), Some(&new_tmp));
    assert_eq!(data_bytes(&second), 10 * MIB);
    assert_eq!(env.clock.sleep_count(), 0);
}

#[tokio::test]
async fn s17_without_restart_on_lock_it_waits() {
    let env = env().await;
    let cfg = DriveConfig { restart_on_lock: false, ..chunked(MIB) };

    let (journal, old_tmp, second) = interrupted_then_retried(&env, 3, cfg, false).await;

    assert!(second.iter().all(|r| r.header("x-tmp-file") == old_tmp));
    assert_eq!(journal.saved.lock().unwrap().len(), 1);
    assert!(env.clock.sleep_count() > 0);
}

#[tokio::test]
async fn s18_lost_final_response_is_confirmed_with_get() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(2 * MIB, 5);
    let journal = MemJournal::default();
    env.nas.state().faults.lose_final_response = true;
    let client = env.client_with(chunked(MIB)).await;
    let req = || env.upload_request(&root, "f.bin", &content, MTIME);

    let broken = client.upload(req(), &journal, &TestProgress::default(), None).await;
    let before = uploads(&env).len();
    let item = client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap();

    assert!(matches!(broken, Err(DriveError::Network(_))), "{broken:?}");
    let second = &uploads(&env)[before..];
    assert_eq!(second.len(), 1, "only the query; no data request");
    assert!(second[0].is_upload_query());
    assert_eq!(item.file_id.as_str(), env.nas.child(&root, "f.bin").unwrap());
    assert_eq!(journal.only_tmp_id(), None);
    let get = &env.nas.requests_to(FILES, "get")[0];
    assert_eq!(get.param("path"), format!("\"id:{root}/f.bin\""));
}

async fn lost_final_response_then_remote_differs(change: impl FnOnce(&mut crate::mock_nas::state::Node)) {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(2 * MIB, 6);
    let journal = MemJournal::default();
    env.nas.state().faults.lose_final_response = true;
    let client = env.client_with(chunked(MIB)).await;
    let req = || env.upload_request(&root, "f.bin", &content, MTIME);

    client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap_err();
    let stored = env.nas.child(&root, "f.bin").unwrap();
    change(env.nas.state().tree.nodes.get_mut(&stored).unwrap());
    let before = uploads(&env).len();
    client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap();

    assert_eq!(env.nas.requests_to(FILES, "get").len(), 1);
    assert_eq!(data_bytes(&uploads(&env)[before..]), content.len());
    let node = env.nas.state().tree.nodes[&stored].clone();
    assert_eq!(node.modified_time, MTIME);
    assert!(node.content == content);
}

#[tokio::test]
async fn s18_lost_final_response_with_another_modified_time_uploads_again() {
    lost_final_response_then_remote_differs(|node| node.modified_time = MTIME - 60).await;
}

#[tokio::test]
async fn s18_lost_final_response_with_another_size_uploads_again() {
    lost_final_response_then_remote_differs(|node| node.content.truncate(MIB)).await;
}

#[tokio::test]
async fn s18_lost_final_response_with_the_item_gone_uploads_again() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(2 * MIB, 11);
    let journal = MemJournal::default();
    env.nas.state().faults.lose_final_response = true;
    let client = env.client_with(chunked(MIB)).await;
    let req = || env.upload_request(&root, "f.bin", &content, MTIME);

    client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap_err();
    let stored = env.nas.child(&root, "f.bin").unwrap();
    env.nas.state().tree.nodes.remove(&stored);
    let before = uploads(&env).len();
    let item = client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap();

    assert_eq!(env.nas.requests_to(FILES, "get").len(), 1);
    assert_eq!(data_bytes(&uploads(&env)[before..]), content.len());
    assert!(env.nas.content(item.file_id.as_str()) == content);
    assert_eq!(journal.only_tmp_id(), None);
}

/// Uploads 3 MiB in 1 MiB chunks (q d q d q d) with the session ending at upload request `request`.
/// Returns the request kinds in order: `q` size query, `d` data request.
async fn upload_with_session_ending_at(request: usize) -> String {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(3 * MIB, 10);
    env.nas.state().faults.expire_sessions_at_upload = Some(request);
    let client = env.client_with(chunked(MIB)).await;

    client
        .upload(
            env.upload_request(&root, "f.bin", &content, MTIME),
            &MemJournal::default(),
            &TestProgress::default(),
            None,
        )
        .await
        .unwrap();

    assert_eq!(env.nas.state().logins.len(), 2);
    assert!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()) == content, "content changed by a resent chunk");
    uploads(&env).iter().map(|r| if r.is_upload_query() { 'q' } else { 'd' }).collect()
}

#[tokio::test]
async fn session_expiring_on_an_upload_query_relogs_in_and_resends_the_query() {
    let order = upload_with_session_ending_at(3).await;

    assert_eq!(order, "qdqqdqd", "the rejected query (3rd) is resent once");
}

#[tokio::test]
async fn session_expiring_on_the_last_data_request_queries_again_instead_of_resending() {
    let order = upload_with_session_ending_at(6).await;

    assert_eq!(order, "qdqdqdqd", "after the rejected data request (6th) comes a query, then the data again");
}

#[tokio::test]
async fn cancel_during_a_lock_wait_stops_and_keeps_the_tmp_id() {
    let env = env().await;
    let root = env.nas.my_drive();
    let tmp_id = "abcdefabcdefabcdefabcdefabcdefab";
    let journal = MemJournal::with(key(&root, "f.bin", 3, MTIME), tmp_id);
    env.nas.preload_tmp(tmp_id, vec![1], Some(Duration::from_secs(600)));
    let client = env.client().await;
    let progress = TestProgress::default();
    progress.cancel();

    let result = client.upload(env.upload_request(&root, "f.bin", b"abc", MTIME), &journal, &progress, None).await;

    assert_eq!(result, Err(DriveError::Cancelled));
    assert_eq!(env.clock.sleep_count(), 0);
    assert_eq!(journal.only_tmp_id().as_deref(), Some(tmp_id));
}

#[tokio::test]
async fn s19_resumes_a_journaled_tmp_id_after_restart() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(3 * MIB, 7);
    let journal = MemJournal::with(key(&root, "f.bin", content.len(), MTIME), "0123456789abcdef0123456789abcdef");
    env.nas.preload_tmp("0123456789abcdef0123456789abcdef", content[..MIB].to_vec(), None);
    let client = env.client_with(chunked(MIB)).await;

    client
        .upload(env.upload_request(&root, "f.bin", &content, MTIME), &journal, &TestProgress::default(), None)
        .await
        .unwrap();

    let requests = uploads(&env);
    assert_eq!(requests[0].header("x-tmp-file"), "0123456789abcdef0123456789abcdef");
    assert_eq!(data_bytes(&requests), 2 * MIB);
    assert!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()) == content);
    assert_eq!(journal.only_tmp_id(), None);
}

#[tokio::test]
async fn s24_journal_failure_stops_before_any_request() {
    let env = env().await;
    let journal = MemJournal { fail_save: true, ..MemJournal::default() };
    let client = env.client().await;

    let result = client
        .upload(
            env.upload_request(&env.nas.my_drive(), "f.bin", b"abc", MTIME),
            &journal,
            &TestProgress::default(),
            None,
        )
        .await;

    assert!(matches!(result, Err(DriveError::Journal(_))), "{result:?}");
    assert!(uploads(&env).is_empty());
}

#[tokio::test]
async fn journal_load_failure_stops_before_any_request() {
    let env = env().await;
    let journal = MemJournal { fail_load: true, ..MemJournal::default() };
    let client = env.client().await;

    let result = client
        .upload(
            env.upload_request(&env.nas.my_drive(), "f.bin", b"abc", MTIME),
            &journal,
            &TestProgress::default(),
            None,
        )
        .await;

    assert!(matches!(result, Err(DriveError::Journal(_))), "{result:?}");
    assert!(uploads(&env).is_empty());
    assert!(journal.saved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn journal_remove_failure_is_reported_after_the_upload() {
    let env = env().await;
    let root = env.nas.my_drive();
    let journal = MemJournal { fail_remove: true, ..MemJournal::default() };
    let client = env.client().await;

    let result = client
        .upload(env.upload_request(&root, "f.bin", b"abc", MTIME), &journal, &TestProgress::default(), None)
        .await;

    assert!(matches!(result, Err(DriveError::Journal(_))), "{result:?}");
    assert_eq!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()), b"abc");
    assert!(journal.only_tmp_id().is_some(), "the entry stays when remove fails");
}

#[tokio::test]
async fn s24_broken_first_query_sends_no_data() {
    let env = env().await;
    env.nas.state().faults.drop_next = Some((FILES, "upload"));
    let client = env.client().await;

    let result = client
        .upload(
            env.upload_request(&env.nas.my_drive(), "f.bin", b"abc", MTIME),
            &MemJournal::default(),
            &TestProgress::default(),
            None,
        )
        .await;

    assert!(matches!(result, Err(DriveError::Network(_))), "{result:?}");
    assert_eq!(uploads(&env).len(), 1);
}

#[tokio::test]
async fn s24_lock_that_never_clears_ends_with_upload_locked_at_lock_max_wait() {
    let env = env().await;
    let root = env.nas.my_drive();
    let tmp_id = "fedcba9876543210fedcba9876543210";
    let journal = MemJournal::with(key(&root, "f.bin", 3, MTIME), tmp_id);
    env.nas.preload_tmp(tmp_id, vec![1], Some(Duration::from_secs(36_000)));
    let client = env.client_with(DriveConfig { restart_on_lock: false, ..DriveConfig::default() }).await;

    let result = client
        .upload(env.upload_request(&root, "f.bin", b"abc", MTIME), &journal, &TestProgress::default(), None)
        .await;

    assert_eq!(result, Err(DriveError::UploadLocked));
    let at: Vec<Duration> = uploads(&env).iter().map(|r| r.at).collect();
    assert_eq!((*at.last().unwrap() - at[0]).as_secs(), 720);
    assert_eq!(journal.only_tmp_id().as_deref(), Some(tmp_id));
}

#[tokio::test]
async fn s37_cancel_finishes_the_current_chunk_then_stops() {
    let env = env().await;
    let root = env.nas.my_drive();
    let content = pattern(3 * MIB + MIB / 2, 8);
    let journal = MemJournal::default();
    let client = env.client_with(chunked(MIB)).await;
    let req = || env.upload_request(&root, "f.bin", &content, MTIME);

    let cancelled = client.upload(req(), &journal, &TestProgress::cancelling_after(MIB as u64 + 1), None).await;
    let first: Vec<Recorded> = uploads(&env).into_iter().filter(Recorded::is_upload_data).collect();
    let tmp_id = journal.only_tmp_id().expect("tmp_id kept after cancel");
    let before = uploads(&env).len();
    client.upload(req(), &journal, &TestProgress::default(), None).await.unwrap();

    assert_eq!(cancelled, Err(DriveError::Cancelled));
    assert_eq!(first.iter().map(|r| r.file_len).collect::<Vec<_>>(), [Some(MIB), Some(MIB)]);
    assert!(uploads(&env)[before..].iter().all(|r| r.header("x-tmp-file") == tmp_id));
    assert_eq!(data_bytes(&uploads(&env)[before..]), content.len() - 2 * MIB);
    assert!(env.nas.content(&env.nas.child(&root, "f.bin").unwrap()) == content);
}

#[tokio::test]
async fn s38_changed_local_file_does_not_reuse_the_old_tmp_id() {
    let env = env().await;
    let root = env.nas.my_drive();
    let old_tmp = "00112233445566778899aabbccddeeff";
    let journal = MemJournal::with(key(&root, "f.bin", 3, MTIME), old_tmp);
    env.nas.preload_tmp(old_tmp, vec![9], None);
    let client = env.client().await;

    client
        .upload(env.upload_request(&root, "f.bin", b"abc", MTIME + 1), &journal, &TestProgress::default(), None)
        .await
        .unwrap();

    assert!(uploads(&env).iter().all(|r| r.header("x-tmp-file") != old_tmp));
    assert_eq!(env.nas.tmp_data(old_tmp), Some(vec![9]));
}

#[tokio::test]
async fn upload_progress_reaches_the_file_size() {
    let env = env().await;
    let content = pattern(3 * MIB, 9);
    let progress = TestProgress::default();
    let client = env.client_with(chunked(MIB)).await;

    client
        .upload(
            env.upload_request(&env.nas.my_drive(), "f.bin", &content, MTIME),
            &MemJournal::default(),
            &progress,
            None,
        )
        .await
        .unwrap();

    let updates = progress.updates.lock().unwrap().clone();
    assert_eq!(updates.last(), Some(&(content.len() as u64, content.len() as u64)));
    let largest_gap = updates.windows(2).map(|w| w[1].0.saturating_sub(w[0].0)).max().unwrap();
    assert!(largest_gap <= MIB as u64, "progress gap {largest_gap}");
}
