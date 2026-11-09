//! Diagnosis of intermittent 1002 answers (live-probe §7.4). Run with `--features live-diag`.
//! Sessions here use one login attempt each, so the raw NAS behavior is visible.

use serde_json::json;
use syno_drive::raw::{self, RawError};

use crate::probe::Raw;
use crate::support::{LiveEnv, PinnedTransport};

const FILES: &str = "SYNO.SynologyDrive.Files";
const TEAM_FOLDERS: &str = "SYNO.SynologyDrive.TeamFolders";

async fn login_once() -> Raw {
    let env = LiveEnv::from_env();
    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    Raw::login_once(&env, ch, info).await.expect("login").0
}

async fn team_folders(r: &Raw) -> Result<(), RawError> {
    r.call(TEAM_FOLDERS, "list", 1, &[("offset", "0".into()), ("limit", "1".into())]).await.map(|_| ())
}

/// Logging out session A does not end session B of the same account.
#[tokio::test]
#[ignore]
async fn diag_logout_of_one_session_and_another_session() {
    let b = login_once().await;
    let mut broken = Vec::new();
    for round in 0..30 {
        let a = login_once().await;
        let _ = a.list("/mydrive", 0, 1).await;
        let logout = a.logout().await.map(|_| ());
        let b_files = b.get("/mydrive").await.map(|_| ());
        let b_teams = team_folders(&b).await;
        if logout.is_err() || b_files.is_err() || b_teams.is_err() {
            broken.push(format!("round {round}: A logout {logout:?}; B Files {b_files:?}; B TeamFolders {b_teams:?}"));
        }
    }
    b.logout().await.expect("B logout");
    println!("DIAG logout isolation: {} of 30 rounds broke session B: {broken:?}", broken.len());
}

/// New sessions come and go while a long-lived canary session is checked every round.
#[tokio::test]
#[ignore]
async fn diag_canary_while_new_sessions_fail() {
    let canary = login_once().await;
    let mut events = Vec::new();
    let (mut new_failed, mut canary_failed) = (0, 0);
    let rounds = 200;
    for round in 0..rounds {
        let a = login_once().await;
        let a_first = a.get("/mydrive").await.map(|_| ());
        let b_now = canary.get("/mydrive").await.map(|_| ());
        if a_first.is_err() {
            new_failed += 1;
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let a_later = a.get("/mydrive").await.map(|_| ());
            let a_teams = team_folders(&a).await;
            let next = login_once().await;
            let next_first = next.get("/mydrive").await.map(|_| ());
            next.logout().await.expect("logout");
            events.push(format!(
                "round {round}: new session {a_first:?}, +2s {a_later:?}, TeamFolders {a_teams:?}; canary {b_now:?}; next new session {next_first:?}"
            ));
        }
        if b_now.is_err() {
            canary_failed += 1;
        }
        a.logout().await.expect("logout");
    }
    let _ = canary.logout().await;
    println!(
        "DIAG canary: new sessions failed {new_failed}/{rounds}, canary failed {canary_failed}/{rounds}: {events:#?}"
    );
}

/// Many sessions of one account at once: none is pushed out.
#[tokio::test]
#[ignore]
async fn diag_many_concurrent_sessions() {
    let sessions: Vec<Raw> = futures_util::future::join_all((0..24).map(|_| login_once())).await;
    let mut invalid = Vec::new();
    for (i, s) in sessions.iter().enumerate() {
        if s.get("/mydrive").await.is_err() || team_folders(s).await.is_err() {
            invalid.push(i);
        }
    }
    for s in &sessions {
        let _ = s.logout().await;
    }
    println!("DIAG 24 concurrent sessions: invalid {invalid:?}");
}

/// `get` right after a versioned upload, from the same session and from a new one.
#[tokio::test]
#[ignore]
async fn diag_get_right_after_versioned_upload() {
    let main = login_once().await;
    let (folder_path, folder_id) = main.create_test_folder().await;
    let mut failures = Vec::new();
    let (_, first) = main.upload_whole(&format!("id:{folder_id}/x.txt"), 1, b"v0".to_vec()).await;
    let x = first["file_id"].as_str().unwrap().to_owned();
    for round in 0..30 {
        main.upload_whole(&format!("id:{folder_id}/x.txt"), 2 + round, format!("v{round}").into_bytes()).await;
        let fresh = login_once().await;
        let got_fresh = fresh.get(&format!("id:{x}")).await.map(|_| ());
        let got_main = main.get(&format!("id:{x}")).await.map(|_| ());
        if got_fresh.is_err() || got_main.is_err() {
            let fresh_teams = team_folders(&fresh).await;
            failures.push(format!("round {round}: new {got_fresh:?} (TeamFolders {fresh_teams:?}); same {got_main:?}"));
        }
        fresh.logout().await.expect("fresh logout");
    }
    let files = json!([format!("id:{folder_id}")]).to_string();
    let del = main.call(FILES, "delete", 2, &[("files", files), ("permanent", "false".into())]).await;
    println!("DIAG get after versioned upload: {} failures: {failures:?}", failures.len());
    if let Ok(d) = &del {
        main.wait_task(&crate::probe::s(d, "async_task_id"), &crate::probe::Recorder::discard(), "diag-cleanup").await;
    }
    let root = main.list("/mydrive", 0, 1000).await;
    main.logout().await.expect("logout");
    crate::probe::assert_folder_gone(&root, &folder_path);
}
