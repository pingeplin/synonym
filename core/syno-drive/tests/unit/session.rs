use std::sync::Arc;

use drive_model::{DriveError, DriveRead, FileId};

use serde_json::json;
use syno_drive::{Credentials, DriveClient, Session};

use crate::mock_nas::{AUTH, FILES, TEAM_FOLDERS};
use crate::support::{ACCOUNT, PASSWORD, credentials, env};

#[tokio::test]
async fn s1_login_is_a_post_and_later_requests_carry_sid_and_token() {
    let env = env().await;

    let client = env.client().await;
    client.list(&FileId::from(env.nas.my_drive())).await.unwrap();

    let login = &env.nas.requests_to(AUTH, "login")[0];
    assert_eq!(login.http_method, "POST");
    assert!(!login.url.contains(PASSWORD), "password leaked into the URL");
    for (key, value) in
        [("version", "6"), ("session", "SynologyDrive"), ("format", "sid"), ("enable_syno_token", "yes")]
    {
        assert!(login.body.contains(&format!("{key}={value}")), "login body lacks {key}={value}");
    }
    assert!(login.body.contains(&format!("passwd={PASSWORD}")));
    assert!(login.body.contains(&format!("account={ACCOUNT}")));
    let list = &env.nas.requests_to(FILES, "list")[0];
    let (sid, token) = env.nas.state().sessions.iter().next().map(|(s, t)| (s.clone(), t.clone())).unwrap();
    assert_eq!(list.param("_sid"), sid);
    assert_eq!(list.header("x-syno-token"), token);
    assert!(list.url.contains("_sid="));
}

#[tokio::test]
async fn s2_pinned_upload_version_ignores_a_higher_max_version() {
    let env = env().await;
    assert_eq!(env.nas.state().api_info[FILES]["maxVersion"], json!(11));
    let client = env.client().await;
    let req = env.upload_request(&env.nas.my_drive(), "a.bin", b"hello", 1);

    client_upload(&client, req).await;

    let uploads = env.nas.requests_to(FILES, "upload");
    assert!(!uploads.is_empty());
    assert!(
        uploads.iter().all(|r| r.version == "2"),
        "versions: {:?}",
        uploads.iter().map(|r| &r.version).collect::<Vec<_>>()
    );
}

async fn client_upload(client: &DriveClient, req: drive_model::UploadRequest) {
    use drive_model::DriveWrite;
    let journal = crate::support::MemJournal::default();
    client.upload(req, &journal, &crate::support::TestProgress::default(), None).await.unwrap();
}

#[tokio::test]
async fn s12_logout_ends_the_drive_session() {
    let env = env().await;
    let client = env.client().await;

    client.logout().await.unwrap();

    let logout = env.nas.requests_to(AUTH, "logout");
    assert_eq!(logout.len(), 1);
    assert_eq!(logout[0].param("session"), "SynologyDrive");
    assert!(env.nas.state().sessions.is_empty());
}

#[tokio::test]
async fn s20_expired_session_logs_in_once_and_resends() {
    let env = env().await;
    let client = env.client().await;
    let root = FileId::from(env.nas.my_drive());
    env.nas.add_file(root.as_str(), "f", vec![1], 1);
    env.nas.state().sessions.clear();

    let items = client.list(&root).await.unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(env.nas.state().logins.len(), 2);
}

#[tokio::test]
async fn s20_code_still_answered_after_relogin_returns_the_original_error() {
    let env = env().await;
    let client = env.client().await;
    env.nas.state().reject_sessions = true;

    let result = client.list(&FileId::from(env.nas.my_drive())).await;

    assert_eq!(result, Err(DriveError::Api { code: 1002, api: FILES.into(), method: "list".into() }));
    assert_eq!(env.nas.state().logins.len(), 2);
    assert_eq!(env.nas.requests_to(FILES, "list").len(), 2);
}

#[tokio::test]
async fn s20_team_folders_105_logs_in_once_and_resends() {
    let env = env().await;
    env.nas.state().tree.add_team_folder("Team A");
    let client = env.client().await;
    env.nas.state().faults.expire_sessions_before = Some((TEAM_FOLDERS, "list"));

    let views = client.list_views().await.unwrap();

    assert_eq!(views.len(), 2);
    assert_eq!(env.nas.state().logins.len(), 2);
    assert_eq!(env.nas.requests_to(TEAM_FOLDERS, "list").len(), 2);
}

#[tokio::test]
async fn s39_concurrent_expired_requests_share_one_relogin() {
    let env = env().await;
    let client = Arc::new(env.client().await);
    let root = FileId::from(env.nas.my_drive());
    env.nas.add_file(root.as_str(), "f", vec![1], 1);
    env.nas.state().sessions.clear();

    let lists = (0..3).map(|_| {
        let (client, root) = (client.clone(), root.clone());
        tokio::spawn(async move { client.list(&root).await })
    });
    let results = futures_util::future::join_all(lists).await;

    for result in results {
        assert_eq!(result.unwrap().unwrap().len(), 1);
    }
    assert_eq!(env.nas.state().logins.len(), 2);
    assert_eq!(env.nas.requests_to(FILES, "list").len(), 6, "each list is rejected once and resent once");
}

#[tokio::test]
async fn s36_address_change_keeps_the_sid() {
    let mut env = env().await;
    let b = env.nas.add_listener().await;
    let client = env.client().await;
    let root = FileId::from(env.nas.my_drive());

    client.list(&root).await.unwrap();
    env.transport.switch_to(b);
    client.list(&root).await.unwrap();

    let lists = env.nas.requests_to(FILES, "list");
    assert_eq!(lists.iter().map(|r| r.listener).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(lists[0].param("_sid"), lists[1].param("_sid"));
    assert_eq!(env.nas.state().logins.len(), 1);
}

#[tokio::test]
async fn s24_connect_rejects_unsupported_files_versions() {
    for (field, value) in [("maxVersion", 1), ("minVersion", 3)] {
        let env = env().await;
        env.nas.state().api_info[FILES][field] = json!(value);

        let result = Session::connect(env.transport.clone(), credentials(), None).await;

        match result {
            Err(DriveError::UnsupportedVersion { api, .. }) => assert_eq!(api, FILES, "{field}={value}"),
            other => panic!("{field}={value}: expected UnsupportedVersion, got {:?}", other.map(|_| ())),
        }
        assert!(env.nas.requests_to(AUTH, "login").is_empty());
    }
}

#[tokio::test]
async fn s24_connect_rejects_a_missing_api() {
    let env = env().await;
    env.nas.state().api_info.as_object_mut().unwrap().remove("SYNO.SynologyDrive.Tasks");

    let result = Session::connect(env.transport.clone(), credentials(), None).await;

    assert!(matches!(result, Err(DriveError::UnsupportedVersion { api, .. }) if api == "SYNO.SynologyDrive.Tasks"));
}

#[tokio::test]
async fn s23_unknown_code_and_not_found_are_not_retried() {
    let env = env().await;
    let client = env.client().await;
    let root = FileId::from(env.nas.my_drive());
    env.nas.state().faults.api_error = Some((FILES, "list", 9999));

    let unknown = client.list(&root).await;
    let missing = client.get(&FileId::from("424242")).await;

    assert_eq!(unknown, Err(DriveError::Api { code: 9999, api: FILES.into(), method: "list".into() }));
    assert_eq!(missing, Err(DriveError::NotFound));
    assert_eq!(env.nas.requests_to(FILES, "list").len(), 1);
    assert_eq!(env.nas.requests_to(FILES, "get").len(), 1);
}

#[tokio::test]
async fn s55_files_1054_is_upload_locked_for_every_method_and_is_not_retried() {
    let env = env().await;
    let client = env.client().await;
    let root = FileId::from(env.nas.my_drive());
    env.nas.state().faults.api_error = Some((FILES, "list", 1054));

    let locked = client.list(&root).await;

    assert_eq!(locked, Err(DriveError::UploadLocked));
    assert_eq!(env.nas.requests_to(FILES, "list").len(), 1);
}

#[tokio::test]
#[ignore = "BLOCKED: Auth code 406 is from the DSM guide [L] and not measured (S47 not run); the mock may only use measured codes"]
async fn s23_login_error_codes_map_without_retry() {
    for (code, expected) in
        [(400, DriveError::InvalidCredentials), (404, DriveError::OtpInvalid), (406, DriveError::OtpEnforced)]
    {
        let env = env().await;
        env.nas.state().faults.login_error = Some(code);

        let result = Session::connect(env.transport.clone(), credentials(), None).await;

        assert_eq!(result.map(|_| ()).unwrap_err(), expected);
        assert_eq!(env.nas.requests_to(AUTH, "login").len(), 1);
    }
}

#[tokio::test]
async fn s21_otp_and_device_token() {
    let env = env().await;
    env.nas.state().faults.login_error = Some(403);
    let required = Session::connect(env.transport.clone(), credentials(), None).await;
    assert_eq!(required.map(|_| ()).unwrap_err(), DriveError::OtpRequired);

    env.nas.state().faults.login_error = None;
    let (_, device) = Session::connect(env.transport.clone(), credentials(), Some("123456".into())).await.unwrap();
    let device = device.expect("device token after an OTP login");
    let otp_login = env.nas.state().logins.last().cloned().unwrap();
    assert_eq!(otp_login.get("otp_code").map(String::as_str), Some("123456"));
    assert_eq!(otp_login.get("enable_device_token").map(String::as_str), Some("yes"));
    assert!(otp_login.contains_key("device_name"));
    assert_eq!(secrecy::ExposeSecret::expose_secret(&device.did), env.nas.state().did);

    let with_device = Credentials { device: Some(device), ..credentials() };
    Session::connect(env.transport.clone(), with_device, None).await.unwrap();
    let device_login = env.nas.state().logins.last().cloned().unwrap();
    assert!(device_login.contains_key("device_id") && device_login.contains_key("device_name"));
    assert!(!device_login.contains_key("otp_code"));
}
