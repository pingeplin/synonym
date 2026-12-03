//! "Live upload and download resume" (`live-slow`): an upload interrupted inside chunk 3 over HTTP/1.1 (large-upload.md §3.4).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use drive_model::{Progress, UploadRequest};
use syno_drive::DriveConfig;
use syno_drive::raw::{self, RawError};

use crate::harness::{MemJournal, Sandbox, with_sandbox};
use crate::probe::Raw;
use crate::support::{LiveEnv, PinnedTransport};

const MIB: u64 = 1024 * 1024;
const SIZE: usize = 64 * MIB as usize;
const ABORT_AFTER: u64 = 20 * MIB;
const MTIME: i64 = 1_600_000_000;

#[derive(Default)]
struct Watch {
    done: AtomicU64,
    first: Mutex<Option<u64>>,
}

impl Progress for Watch {
    fn update(&self, done: u64, _total: u64) {
        self.done.store(done, Ordering::SeqCst);
        self.first.lock().unwrap().get_or_insert(done);
    }
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn content() -> Vec<u8> {
    (0..SIZE).map(|i| (i as u8).wrapping_mul(97).wrapping_add((i >> 20) as u8)).collect()
}

fn config(restart_on_lock: bool) -> DriveConfig {
    DriveConfig { chunk_size: 8 * MIB, restart_on_lock, ..DriveConfig::default() }
}

async fn raw_session() -> Raw {
    let env = LiveEnv::from_env();
    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    Raw::login(&env, ch, info).await.expect("raw login").0
}

/// Starts the upload, aborts it once more than 20 MiB were sent, and checks that the next query is 1054.
/// The abort must close the TCP connection (large-upload.md §3.4), which needs HTTP/1.1 on the transfer client.
async fn assert_transfer_speaks_http1() {
    let env = LiveEnv::from_env();
    let transport = PinnedTransport::new(&env);
    let response = transport.channels().transfer.get(env.base_url.clone()).send().await.expect("probe request");
    assert_eq!(response.version(), reqwest::Version::HTTP_11, "Live upload and download resume: needs an HTTP/1.1 transfer client");
}

async fn interrupt(sb: &Arc<Sandbox>, req: &UploadRequest, journal: &Arc<MemJournal>) {
    assert_transfer_speaks_http1().await;
    let watch = Arc::new(Watch::default());
    let (task_sb, task_req, task_journal, task_watch) = (sb.clone(), req.clone(), journal.clone(), watch.clone());
    let started = Instant::now();
    let upload = tokio::spawn(async move { task_sb.upload(task_req, &task_journal, &*task_watch).await });
    while watch.done.load(Ordering::SeqCst) <= ABORT_AFTER {
        assert!(started.elapsed() < Duration::from_secs(300), "upload too slow to reach 20 MiB");
        assert!(!upload.is_finished(), "upload ended before the abort point");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    upload.abort();
    let _ = upload.await;
    let sent = watch.done.load(Ordering::SeqCst);
    let speed = sent as f64 / started.elapsed().as_secs_f64() / MIB as f64;
    println!("Live upload and download resume: aborted after {sent} bytes; measured {speed:.1} MiB/s");

    let tmp_id = journal.tmp_id().expect("tmp_id kept after the abort");
    let raw = raw_session().await;
    raw.confine(sb.write_guard());
    let target = format!("id:{}/{}", req.parent, req.name);
    let first = raw.slice(&target, &tmp_id, MTIME, false, Vec::new()).await;
    raw.logout().await.expect("raw logout");
    println!("Live upload and download resume: first query after the abort: {first:?}");
    assert_eq!(first, Err(RawError::Api { code: 1054 }), "Live upload and download resume: premise: the first query after an abort must be 1054");
}

#[tokio::test]
#[ignore]
async fn restart_with_new_tmp_id_when_resending_is_faster() {
    with_sandbox(config(true), |sb| async move {
        let content = content();
        let req = sb.request(&sb.folder, "s26a.bin", &content, MTIME);
        let journal = Arc::new(MemJournal::default());
        interrupt(&sb, &req, &journal).await;
        let old_tmp = journal.tmp_id().unwrap();

        let watch = Watch::default();
        let resent = Instant::now();
        let item = sb.upload(req, &journal, &watch).await.expect("upload after the abort");
        println!("Live locked upload restarts from zero: finished {:.1} s after the abort", resent.elapsed().as_secs_f64());

        let restarted_from = watch.first.lock().unwrap().expect("progress after the abort");
        assert!(resent.elapsed() < Duration::from_secs(300), "Live locked upload restarts from zero: waited for the lock instead of restarting");
        assert!(restarted_from < 8 * MIB, "Live locked upload restarts from zero: resumed at {restarted_from} instead of starting over");
        assert_ne!(journal.tmp_id(), Some(old_tmp));
        assert_eq!(item.size, SIZE as u64);
        assert!(sb.download_bytes(&item.file_id).await == content, "Live locked upload restarts from zero: downloaded content differs");
    })
    .await;
}

#[tokio::test]
#[ignore]
async fn wait_for_the_lock_and_resume() {
    with_sandbox(config(false), |sb| async move {
        let content = content();
        let req = sb.request(&sb.folder, "s26b.bin", &content, MTIME);
        let journal = Arc::new(MemJournal::default());
        interrupt(&sb, &req, &journal).await;
        let aborted = Instant::now();

        let watch = Watch::default();
        let item = sb.upload(req, &journal, &watch).await.expect("upload after the lock");
        let resumed_from = watch.first.lock().unwrap().expect("progress after the lock");
        println!("Live locked upload resumes after the lock: lock + resume took {:.0} s; resumed from byte {resumed_from}", aborted.elapsed().as_secs_f64());

        assert!(aborted.elapsed() > Duration::from_secs(60), "Live locked upload resumes after the lock: did not wait for the lock");
        assert!(resumed_from >= 16 * MIB, "Live locked upload resumes after the lock: resumed from {resumed_from}: not the same tmp_id, or bytes were lost");
        assert_eq!(journal.tmp_id(), None);
        assert_eq!(item.size, SIZE as u64);
        assert!(sb.download_bytes(&item.file_id).await == content, "Live locked upload resumes after the lock: downloaded content differs");
        let half = SIZE / 2;
        let id = item.file_id.to_string();
        let raw = raw_session().await;
        let tail = raw::download(
            raw.target(&raw.ch.transfer, "SYNO.SynologyDrive.Files"),
            &format!("id:{id}"),
            2,
            Some(half as u64),
        )
        .await
        .expect("range download");
        let status = tail.status().as_u16();
        let tail = tail.bytes().await.expect("range body");
        raw.logout().await.expect("raw logout");
        assert_eq!(status, 206);
        assert!(tail.as_ref() == &content[half..], "Live locked upload resumes after the lock: range download differs");
    })
    .await;
}
