use std::sync::Arc;
use std::time::{Duration, Instant};

use drive_model::{DriveError, DriveRead, DriveWrite, FileId};
use syno_drive::DriveConfig;

use crate::mock_nas::{FILES, UploadDrop};
use crate::support::{CONTROL_AGENT, KIB, MIB, MemJournal, TRANSFER_AGENT, TestProgress, chunked, env, pattern};

#[tokio::test]
async fn s6_download_streams_the_whole_file() {
    let env = env().await;
    let content = pattern(5 * MIB, 1);
    let file = env.nas.add_file(&env.nas.my_drive(), "big.bin", content.clone(), 1);
    let client = env.client().await;
    let dest = env.dir.path().join("out.bin");
    let progress = TestProgress::default();

    client.download(&FileId::from(file), &dest, &progress).await.unwrap();

    assert!(std::fs::read(&dest).unwrap() == content);
    assert_eq!(progress.last().map(|(done, _)| done), Some(5 * MIB as u64));
    assert_eq!(env.nas.requests_to(FILES, "download")[0].header("user-agent"), TRANSFER_AGENT);
    let updates = progress.updates.lock().unwrap().clone();
    let largest_gap = updates.windows(2).map(|w| w[1].0 - w[0].0).max().unwrap();
    assert!(largest_gap <= MIB as u64, "progress gap {largest_gap}");
}

#[tokio::test]
async fn s13_download_resumes_with_range_after_a_break() {
    let env = env().await;
    let content = pattern(5 * MIB, 2);
    let file = env.nas.add_file(&env.nas.my_drive(), "big.bin", content.clone(), 1);
    env.nas.state().faults.download_drop = Some((2 * MIB, 1));
    let client = env.client().await;
    let dest = env.dir.path().join("out.bin");

    client.download(&FileId::from(file), &dest, &TestProgress::default()).await.unwrap();

    let requests = env.nas.requests_to(FILES, "download");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].header("range"), "");
    assert_eq!(requests[1].header("range"), "bytes=2097152-");
    assert!(std::fs::read(&dest).unwrap() == content);
}

/// Defensive: the NAS answers 206 (live-probe §3, §7.1). This guards against a proxy that ignores `Range`.
#[tokio::test]
async fn s14_resume_answered_with_200_rewrites_from_the_start() {
    let env = env().await;
    let content = pattern(5 * MIB, 3);
    let file = env.nas.add_file(&env.nas.my_drive(), "big.bin", content.clone(), 1);
    {
        let mut s = env.nas.state();
        s.faults.download_drop = Some((2 * MIB, 1));
        s.faults.ignore_range = true;
    }
    let client = env.client().await;
    let dest = env.dir.path().join("out.bin");

    client.download(&FileId::from(file), &dest, &TestProgress::default()).await.unwrap();

    assert_eq!(env.nas.requests_to(FILES, "download")[1].header("range"), "bytes=2097152-");
    assert!(std::fs::read(&dest).unwrap() == content);
}

#[tokio::test]
async fn s41_download_replaces_a_longer_existing_file() {
    let env = env().await;
    let content = pattern(100 * KIB, 4);
    let file = env.nas.add_file(&env.nas.my_drive(), "small.bin", content.clone(), 1);
    let client = env.client().await;
    let dest = env.local_file("existing.bin", &pattern(MIB, 9));

    client.download(&FileId::from(file), &dest, &TestProgress::default()).await.unwrap();

    assert!(std::fs::read(&dest).unwrap() == content);
}

/// Defensive, not NAS behavior: a proxy or relay answers with an error page instead of the file.
#[tokio::test]
async fn download_error_page_is_retried_not_saved() {
    let env = env().await;
    let content = pattern(MIB, 8);
    let file = env.nas.add_file(&env.nas.my_drive(), "f.bin", content.clone(), 1);
    env.nas.state().faults.download_status = Some((502, 1));
    let client = env.client().await;
    let dest = env.dir.path().join("out.bin");

    client.download(&FileId::from(file), &dest, &TestProgress::default()).await.unwrap();

    assert_eq!(env.nas.requests_to(FILES, "download").len(), 2);
    assert!(std::fs::read(&dest).unwrap() == content);
}

#[tokio::test]
async fn download_error_pages_until_the_limit_fail() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "f.bin", pattern(MIB, 8), 1);
    env.nas.state().faults.download_status = Some((502, usize::MAX));
    let client = env.client().await;

    let result = client.download(&FileId::from(file), &env.dir.path().join("out.bin"), &TestProgress::default()).await;

    assert!(matches!(result, Err(DriveError::Network(_))), "{result:?}");
}

#[tokio::test]
async fn s46_missing_local_file_is_local_io_and_sends_nothing() {
    let env = env().await;
    let client = env.client().await;
    let before = env.nas.requests().len();
    let req = drive_model::UploadRequest {
        local_path: env.dir.path().join("does-not-exist.bin"),
        parent: env.nas.my_drive().into(),
        name: "x.bin".into(),
        modified_time: 1,
    };

    let result = client.upload(req, &MemJournal::default(), &TestProgress::default(), None).await;

    assert!(matches!(result, Err(DriveError::LocalIo(_))), "{result:?}");
    assert_eq!(env.nas.requests().len(), before);
}

#[tokio::test]
async fn s46_unwritable_destination_is_local_io_not_network() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "f.bin", pattern(KIB, 1), 1);
    let client = env.client().await;

    let result = client
        .download(&FileId::from(file), &env.dir.path().join("no-such-dir").join("out.bin"), &TestProgress::default())
        .await;

    assert!(matches!(result, Err(DriveError::LocalIo(_))), "{result:?}");
}

#[tokio::test]
async fn s42_download_gives_up_after_the_resume_limit() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "big.bin", pattern(10 * MIB, 5), 1);
    env.nas.state().faults.download_drop = Some((MIB, usize::MAX));
    let client = env.client_with(DriveConfig { download_resume_attempts: 3, ..DriveConfig::default() }).await;

    let result = client.download(&FileId::from(file), &env.dir.path().join("out.bin"), &TestProgress::default()).await;

    assert!(matches!(result, Err(DriveError::Network(_))), "{result:?}");
    assert_eq!(env.nas.requests_to(FILES, "download").len(), 4);
}

#[tokio::test]
async fn download_cancel_stops_at_once() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "big.bin", pattern(5 * MIB, 6), 1);
    let client = env.client().await;

    let result = client
        .download(&FileId::from(file), &env.dir.path().join("out.bin"), &TestProgress::cancelling_after(MIB as u64))
        .await;

    assert_eq!(result, Err(DriveError::Cancelled));
}

#[tokio::test]
async fn s35_only_control_requests_report_connection_state() {
    let env = env().await;
    let root = FileId::from(env.nas.my_drive());
    let client = env.client_with(chunked(MIB)).await;

    env.transport.reset_counts();
    env.nas.state().faults.drop_next = Some((FILES, "list"));
    let dropped = client.list(&root).await;
    assert!(matches!(dropped, Err(DriveError::Network(_))), "{dropped:?}");
    assert_eq!(env.transport.counts(), (0, 1));

    env.transport.reset_counts();
    env.nas.state().faults.api_error = Some((FILES, "list", 9999));
    let nas_error = client.list(&root).await;
    assert!(matches!(nas_error, Err(DriveError::Api { code: 9999, .. })));
    assert_eq!(env.transport.counts(), (1, 0));

    env.transport.reset_counts();
    env.nas.state().faults.upload_drop =
        Some(UploadDrop { data_request: 1, after_bytes: 100 * KIB, lock: Duration::from_secs(600) });
    let req = env.upload_request(root.as_str(), "a.bin", &pattern(MIB, 1), 1);
    let upload = client.upload(req, &MemJournal::default(), &TestProgress::default(), None).await;
    assert!(matches!(upload, Err(DriveError::Network(_))), "{upload:?}");
    assert_eq!(env.transport.counts().1, 0);
}

#[tokio::test]
async fn s22_list_during_a_slow_upload_uses_another_connection() {
    let env = env().await;
    let root = env.nas.my_drive();
    env.nas.state().faults.throttle_upload_bytes_per_sec = Some(256 * KIB as u64);
    let client = Arc::new(env.client().await);
    let req = env.upload_request(&root, "slow.bin", &pattern(8 * MIB, 7), 1);

    let uploader = client.clone();
    let upload =
        tokio::spawn(async move { uploader.upload(req, &MemJournal::default(), &TestProgress::default(), None).await });
    let deadline = Instant::now() + Duration::from_secs(5);
    let is_data = |r: &crate::mock_nas::Recorded| r.header("x-file-chunk-end") == "true";
    while !env.nas.requests_to(FILES, "upload").iter().any(is_data) {
        assert!(Instant::now() < deadline, "the upload data request never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    client.list(&FileId::from(root)).await.unwrap();
    let elapsed = started.elapsed();
    upload.abort();

    assert!(elapsed < Duration::from_secs(1), "list took {elapsed:?}");
    let data = env.nas.requests_to(FILES, "upload").into_iter().find(is_data).unwrap();
    assert!(data.file_len.is_none(), "the upload finished before list ran; the test proves nothing");
    let list = env.nas.requests_to(FILES, "list").pop().unwrap();
    assert_ne!(list.port, data.port);
    assert_eq!(list.header("user-agent"), CONTROL_AGENT);
    assert_eq!(data.header("user-agent"), TRANSFER_AGENT);
}
