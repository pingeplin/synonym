use std::future::Future;
use std::sync::Arc;

use drive_model::{DriveError, DriveRead, FileId, ItemKind, TaskOutcome, ViewKind};
use secrecy::SecretString;
use serde_json::{Value, json};
use syno_drive::raw::{self, RawError, json_string};
use syno_drive::{Credentials, DriveConfig, Session};

use crate::harness::{connect, credentials, with_sandbox};
use crate::probe::Raw;
use crate::support::{LiveEnv, PinnedTransport};

const FILES: &str = "SYNO.SynologyDrive.Files";
const MIB: usize = 1024 * 1024;
const MTIME: i64 = 1_600_000_000;

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed).rotate_left((i / 251) as u32 % 8)).collect()
}

/// A raw-layer session for comparisons the typed client cannot express; always logged out.
async fn with_raw<F, Fut, T>(f: F) -> T
where
    F: FnOnce(Arc<Raw>) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let env = LiveEnv::from_env();
    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    let (session, _) = Raw::login(&env, ch, info).await.expect("raw login");
    let session = Arc::new(session);
    let outcome = tokio::spawn(f(session.clone())).await;
    session.logout().await.expect("raw logout");
    outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic.into_panic()))
}

#[tokio::test]
#[ignore]
async fn basic_flow() {
    with_sandbox(DriveConfig::default(), |sb| async move {
        let views = sb.client.list_views().await.unwrap();
        assert_eq!(views.iter().filter(|v| v.kind == ViewKind::MyDrive).count(), 1);
        let sub = sb.create_folder(&sb.folder, "sub").await;
        assert_eq!(sub.kind, ItemKind::Folder);
        let content = pattern(MIB, 1);

        let uploaded = sb.upload_bytes(&sb.folder, "one.bin", &content, MTIME).await;
        let listed = sb.client.list(&sb.folder).await.unwrap();
        let downloaded = sb.download_bytes(&uploaded.file_id).await;
        let renamed = sb.rename(&uploaded.file_id, "renamed.bin").await;
        let moved = sb.move_to(&uploaded.file_id, &sub.file_id).await;
        let deleted = sb.delete(&uploaded.file_id).await;

        assert_eq!(uploaded.size, MIB as u64);
        assert_eq!(uploaded.modified_time, MTIME);
        assert!(listed.iter().any(|i| i.file_id == uploaded.file_id));
        assert!(downloaded == content, "downloaded content differs");
        assert_eq!(renamed.name, "renamed.bin");
        let TaskOutcome::Succeeded { targets } = moved else { panic!("move: {moved:?}") };
        assert_eq!(targets[0].file_id, uploaded.file_id, "move kept the file_id (autorename)");
        assert_eq!(targets[0].parent_id, sub.file_id);
        assert!(matches!(deleted, TaskOutcome::Succeeded { .. } | TaskOutcome::Unknown), "delete: {deleted:?}");
        assert!(sb.client.list(&sub.file_id).await.unwrap().is_empty());
    })
    .await;
}

#[tokio::test]
#[ignore]
async fn id_paths_match_ordinary_paths() {
    with_sandbox(DriveConfig::default(), |sb| async move {
        let folder_path = format!("/mydrive/{}", sb.folder_name);
        let x = sb.upload_bytes(&sb.folder, "x.txt", b"x content", MTIME).await;
        let sub = sb.create_folder(&sb.folder, "sub").await;
        let renamed = sb.rename(&x.file_id, "y.txt").await;
        assert_eq!(renamed.file_id, x.file_id);

        let (folder_id, x_id, sub_id) = (sb.folder.to_string(), x.file_id.to_string(), sub.file_id.to_string());
        let guard = sb.write_guard();
        let checks = with_raw(move |r| async move {
            r.confine(guard);
            let by_id = r.get(&format!("id:{x_id}")).await.unwrap();
            let by_path = r.get(&format!("{folder_path}/y.txt")).await.unwrap();
            let list_id = r.list(&format!("id:{folder_id}"), 0, 100).await.unwrap();
            let list_path = r.list(&folder_path, 0, 100).await.unwrap();
            let created = r
                .call(
                    FILES,
                    "create",
                    2,
                    &[("path", json_string(&format!("{folder_path}/sub2"))), ("type", json_string("folder"))],
                )
                .await;
            let (_, uploaded) = r.upload_whole(&format!("{folder_path}/z.txt"), MTIME, b"z".to_vec()).await;
            let moved = r
                .call(
                    FILES,
                    "move",
                    2,
                    &[
                        ("files", json!([format!("{folder_path}/z.txt")]).to_string()),
                        ("to_parent_folder", json_string(&format!("{folder_path}/sub"))),
                        ("conflict_action", json_string("autorename")),
                    ],
                )
                .await
                .unwrap();
            let rec = crate::probe::Recorder::discard();
            let task = r.wait_task(&crate::probe::s(&moved, "async_task_id"), &rec, "s27").await;
            let deleted = r
                .call(
                    FILES,
                    "delete",
                    2,
                    &[
                        ("files", json!([format!("{folder_path}/sub/z.txt")]).to_string()),
                        ("permanent", "false".into()),
                    ],
                )
                .await;
            (by_id == by_path, list_id == list_path, created.is_ok(), uploaded, task, deleted.is_ok(), sub_id)
        })
        .await;
        let (get_same, list_same, created_by_path, uploaded, task, deleted_by_path, sub_id) = checks;

        assert!(get_same, "get by id: and by path differ");
        assert!(list_same, "list by id: and by path differ");
        assert!(created_by_path);
        assert_eq!(task["result"]["targets"][0]["file_id"], uploaded["file_id"]);
        assert_eq!(task["result"]["targets"][0]["parent_id"], Value::String(sub_id));
        assert!(deleted_by_path);
    })
    .await;
}

#[tokio::test]
#[ignore]
async fn identity_hash_and_versions() {
    with_sandbox(DriveConfig::default(), |sb| async move {
        let first = sb.upload_bytes(&sb.folder, "x.txt", b"first content", MTIME).await;
        let renamed = sb.rename(&first.file_id, "x2.txt").await;
        let after_rename = sb.client.get(&first.file_id).await.unwrap();
        let revisions_before = revisions(&first.file_id).await;
        let second = sb.upload_bytes(&sb.folder, "x2.txt", b"second content", MTIME + 1).await;
        let after_upload = sb.client.get(&first.file_id).await.unwrap();
        let revisions_after = revisions(&first.file_id).await;

        assert_eq!(renamed.file_id, first.file_id, "Live file id stays the same: rename changed file_id");
        assert_eq!(after_rename.file_id, first.file_id);
        assert_eq!(second.file_id, first.file_id, "Live file id stays the same: versioned upload changed file_id");
        assert_eq!(after_upload.file_id, first.file_id);
        assert_eq!(after_rename.hash, first.hash, "Live rename keeps the hash: rename changed hash");
        assert_ne!(after_upload.hash, after_rename.hash, "Live rename keeps the hash: new content kept the hash");
        assert_eq!(revisions_after, revisions_before + 1, "Live versioned upload adds a revision: versioned upload did not add one revision");
        println!("Live versioned upload adds a revision: revisions: before upload {revisions_before}, after {revisions_after}");
    })
    .await;
}

async fn revisions(id: &FileId) -> u64 {
    let path = format!("id:{id}");
    with_raw(move |r| async move { r.get(&path).await.unwrap()["revisions"].as_u64().unwrap() }).await
}

#[tokio::test]
#[ignore]
async fn logged_out_session_error_code() {
    let (files, team_folders) = with_raw(|r| async move {
        let env = LiveEnv::from_env();
        let (stale, _) = Raw::login(&env, r.ch.clone(), r.info.clone()).await.unwrap();
        stale.logout().await.unwrap();
        let files = stale.list("/mydrive", 0, 1).await;
        let team_folders = stale
            .call("SYNO.SynologyDrive.TeamFolders", "list", 1, &[("offset", "0".into()), ("limit", "1".into())])
            .await;
        (files, team_folders)
    })
    .await;

    println!("Live logged-out session error codes: with a logged-out sid: Files list {files:?}; TeamFolders list {team_folders:?}");
    assert_eq!(files, Err(RawError::Api { code: 1002 }), "Live logged-out session error codes: Files list");
    assert_eq!(team_folders, Err(RawError::Api { code: 105 }), "Live logged-out session error codes: TeamFolders list");
}

#[tokio::test]
#[ignore]
async fn two_sessions_of_one_account() {
    let env = LiveEnv::from_env();
    let a = connect(&env, Arc::new(PinnedTransport::new(&env)), DriveConfig::default()).await;
    let b = connect(&env, Arc::new(PinnedTransport::new(&env)), DriveConfig::default()).await;
    let root = crate::harness::my_drive_root(&a).await;

    let mut results = Vec::new();
    for _ in 0..5 {
        results.push(a.list(&root).await.is_ok());
        results.push(b.list(&root).await.is_ok());
    }
    a.logout().await.unwrap();
    let b_after = b.list(&root).await;
    b.logout().await.unwrap();

    assert!(results.iter().all(|ok| *ok), "interleaved lists: {results:?}");
    assert!(b_after.is_ok(), "B after A logged out: {b_after:?}");
}

#[tokio::test]
#[ignore]
async fn not_found_codes() {
    with_sandbox(DriveConfig::default(), |sb| async move {
        let x = sb.upload_bytes(&sb.folder, "x.txt", b"x", MTIME).await;
        let deleted = sb.delete(&x.file_id).await;
        let typed_deleted = sb.client.get(&x.file_id).await;
        let never = sb.client.get(&FileId::from(format!("{}/no-such-file", sb.folder))).await;
        let x_id = x.file_id.to_string();
        let folder = sb.folder.to_string();
        let (raw_deleted, raw_never) = with_raw(move |r| async move {
            (r.get(&format!("id:{x_id}")).await, r.get(&format!("id:{folder}/no-such-file")).await)
        })
        .await;

        println!("Live not-found error codes: delete outcome: {deleted:?}");
        println!(
            "Live not-found error codes: raw get of the deleted item: {:?}",
            raw_deleted.as_ref().map(
                |v| json!({"removed": v["removed"], "file_id_same": v["file_id"] == json!(x.file_id.to_string())})
            )
        );
        println!("Live not-found error codes: raw get of a path that never existed: {raw_never:?}");
        println!("Live not-found error codes: DriveClient::get of the deleted item: {typed_deleted:?}");
        assert_eq!(raw_never, Err(RawError::Api { code: 1003 }));
        assert_eq!(never, Err(DriveError::NotFound));
        assert_eq!(typed_deleted, Err(DriveError::NotFound), "a trashed item must read as NotFound");
        assert_eq!(raw_deleted.map(|v| v["removed"].clone()), Ok(json!(true)), "the NAS answers removed: true");
    })
    .await;
}

#[tokio::test]
#[ignore]
async fn wrong_password_code() {
    if std::env::var("HM_TEST_ALLOW_BAD_LOGIN").as_deref() != Ok("1") {
        println!("Live wrong password error code: SKIPPED: set HM_TEST_ALLOW_BAD_LOGIN=1 to try one bad login");
        return;
    }
    let env = LiveEnv::from_env();
    let bad = Credentials { password: SecretString::from("definitely-wrong-password".to_owned()), ..credentials(&env) };

    let result = Session::connect(Arc::new(PinnedTransport::new(&env)), bad, None).await;

    println!("Live wrong password error code: wrong password: {:?}", result.as_ref().map(|_| ()));
    assert!(matches!(result, Err(DriveError::InvalidCredentials)), "{:?}", result.map(|_| ()));
}

#[tokio::test]
#[ignore]
async fn enforced_two_factor_code() {
    let Ok(account) = std::env::var("HM_TEST_ENFORCED_2FA_ACCOUNT") else {
        println!("Live enforced two-factor error code: SKIPPED: HM_TEST_ENFORCED_2FA_ACCOUNT is not set");
        return;
    };
    let env = LiveEnv::from_env();
    let password = std::env::var("HM_TEST_ENFORCED_2FA_PASSWORD").expect("HM_TEST_ENFORCED_2FA_PASSWORD");
    let cred = Credentials { account, password: SecretString::from(password), device: None };

    let outcome = match Session::connect(Arc::new(PinnedTransport::new(&env)), cred, None).await {
        Ok((session, _)) => session.logout().await,
        Err(e) => Err(e),
    };

    println!("Live enforced two-factor error code: enforced 2FA that is not set up: {outcome:?}");
    assert_eq!(outcome, Err(DriveError::OtpEnforced));
}

#[tokio::test]
#[ignore]
async fn two_factor_login() {
    let Ok(account) = std::env::var("HM_TEST_2FA_ACCOUNT") else {
        println!("Live two-factor sign-in flow: SKIPPED: HM_TEST_2FA_ACCOUNT is not set");
        return;
    };
    let env = LiveEnv::from_env();
    let password = std::env::var("HM_TEST_2FA_PASSWORD").expect("HM_TEST_2FA_PASSWORD");
    let otp = std::env::var("HM_TEST_OTP").expect("HM_TEST_OTP");
    let transport = || -> Arc<dyn syno_drive::Transport> { Arc::new(PinnedTransport::new(&env)) };
    let cred = Credentials { account, password: SecretString::from(password), device: None };

    let required = Session::connect(transport(), cred.clone(), None).await.map(|_| ());
    let invalid = Session::connect(transport(), cred.clone(), Some("000000".into())).await.map(|_| ());
    let (session, device) = Session::connect(transport(), cred.clone(), Some(otp)).await.expect("OTP login");
    session.logout().await.unwrap();
    let device = device.expect("DeviceToken after an OTP login");
    let remembered =
        Session::connect(transport(), Credentials { device: Some(device), ..cred }, None).await.expect("device login");
    remembered.0.logout().await.unwrap();

    println!("Live two-factor sign-in flow: without OTP: {required:?}; wrong OTP: {invalid:?}");
    assert_eq!(required, Err(DriveError::OtpRequired));
    assert_eq!(invalid, Err(DriveError::OtpInvalid));
}

#[tokio::test]
#[ignore]
async fn sync_core_a1_list_and_get_agree_on_visible_fields() {
    with_sandbox(DriveConfig::default(), |sb| async move {
        sb.upload_bytes(&sb.folder, "f.txt", b"content", MTIME).await;
        sb.create_folder(&sb.folder, "d").await;

        let listed = sb.client.list(&sb.folder).await.unwrap();

        for item in listed {
            let got = sb.client.get(&item.file_id).await.unwrap();
            assert_eq!(item, got, "list and get differ");
        }
    })
    .await;
}
