//! "Live temporary upload retention is observed" (premise #14, observation only): how long an unfinished temporary upload file stays on the NAS.
//! Queries can extend the retention and recreate an empty file after a purge (large-upload.md §3.3),
//! so the printed duration is a lower bound.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{Value, json};
use syno_drive::raw::{self, RawError};

use crate::probe::{Raw, Recorder, assert_folder_gone, new_tmp_id, result_value, s};
use crate::support::{LiveEnv, PinnedTransport, with_cleanup};

const FILES: &str = "SYNO.SynologyDrive.Files";
const MIB: usize = 1024 * 1024;

type Sessions = Arc<tokio::sync::Mutex<Vec<Arc<Raw>>>>;

fn throttled_body(total: usize) -> reqwest::Body {
    let stream = futures_util::stream::unfold(0usize, move |sent| async move {
        if sent >= total {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let chunk = Bytes::from(vec![0x5a; MIB.min(total - sent)]);
        let len = chunk.len();
        Some((Ok::<_, std::io::Error>(chunk), sent + len))
    });
    reqwest::Body::wrap_stream(stream)
}

async fn query(raw: &Raw, target: &str, tmp_id: &str) -> Result<Value, RawError> {
    raw.slice(target, tmp_id, 1_600_000_000, false, Vec::new()).await
}

#[tokio::test]
#[ignore]
async fn unfinished_tmp_file_retention() {
    let env = LiveEnv::from_env();
    let out = crate::probe::probe_out();
    std::fs::create_dir_all(&out).unwrap();
    let rec = Arc::new(Recorder { out, observations: Mutex::new(Vec::new()) });
    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    let (main, _) = Raw::login(&env, ch, info).await.expect("login");
    let main = Arc::new(main);
    let sessions: Sessions = Arc::new(tokio::sync::Mutex::new(vec![main.clone()]));
    let (folder_path, folder_id) = main.create_test_folder().await;

    let (bs, br, bf) = (sessions.clone(), rec.clone(), folder_id.clone());
    let body = async move { observe_retention(bs, &br, &bf).await };
    let (cs, cr) = (sessions.clone(), rec.clone());
    let cleanup = async move {
        let (janitor, _) =
            Raw::login(&LiveEnv::from_env(), main.ch.clone(), main.info.clone()).await.expect("cleanup login");
        janitor.confine(main.guard());
        let del = janitor
            .call(
                FILES,
                "delete",
                2,
                &[("files", json!([format!("id:{folder_id}")]).to_string()), ("permanent", "false".into())],
            )
            .await;
        if let Ok(d) = &del {
            janitor.wait_task(&s(d, "async_task_id"), &cr, "cleanup").await;
        }
        let root = janitor.list("/mydrive", 0, 1000).await;
        cr.observe("cleanup logout", result_value(&janitor.logout().await));
        for session in cs.lock().await.iter() {
            let _ = session.logout().await;
        }
        cr.flush();
        assert_folder_gone(&root, &folder_path);
    };
    with_cleanup(body, cleanup).await;
}

async fn observe_retention(sessions: Sessions, rec: &Recorder, folder_id: &str) {
    let mut session = sessions.lock().await[0].clone();
    let target = format!("id:{folder_id}/retention.bin");
    let tmp_id = new_tmp_id();
    let total = 64 * MIB;

    let (us, ut, uid) = (session.clone(), target.clone(), tmp_id.clone());
    let upload = tokio::spawn(async move {
        us.slice_body(&ut, &uid, 1_600_000_000, true, throttled_body(total), total as u64).await
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    upload.abort();
    let aborted_at = Instant::now();
    let _ = upload.await;

    let first = query(&session, &target, &tmp_id).await;
    rec.observe("Live temporary upload retention is observed: first query after abort", result_value(&first));
    assert_eq!(first, Err(RawError::Api { code: 1054 }), "Live temporary upload retention is observed: premise: the first query after an abort must be 1054");

    let released = loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        match query(&session, &target, &tmp_id).await {
            Err(RawError::Api { code: 1054 }) if aborted_at.elapsed() < Duration::from_secs(20 * 60) => continue,
            other => break other,
        }
    };
    rec.observe("Live temporary upload retention is observed: lock released after seconds", json!(aborted_at.elapsed().as_secs()));
    rec.observe("Live temporary upload retention is observed: query after lock release", result_value(&released));
    rec.flush();

    for round in 1..=8 {
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        let mut result = query(&session, &target, &tmp_id).await;
        if let Err(RawError::Api { code }) = &result
            && *code != 1054
        {
            rec.observe(&format!("Live temporary upload retention is observed: round {round}: error after 15 min idle"), json!(code));
            let (fresh, _) =
                Raw::login(&LiveEnv::from_env(), session.ch.clone(), session.info.clone()).await.expect("re-login");
            fresh.confine(session.guard());
            session = Arc::new(fresh);
            sessions.lock().await.push(session.clone());
            result = query(&session, &target, &tmp_id).await;
        }
        rec.observe(&format!("Live temporary upload retention is observed: round {round} ({} min after release)", round * 15), result_value(&result));
        rec.flush();
        if result.as_ref().is_ok_and(|v| v["tmp_newly_created"] == json!(true)) {
            rec.observe("Live temporary upload retention is observed: temporary file gone; lower bound minutes after release", json!(round * 15));
            break;
        }
    }
}
