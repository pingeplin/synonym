use std::sync::Arc;
use std::time::Duration;

use drive_model::{DriveError, FileId};
use sync_core::{ROOT_CONTAINER, SyncError};
use syno_connect::{ConnectError, Route};
use url::Url;

use super::fake::{FakeConnection, Method};
use super::{Env, Options, sink, token};
use crate::error::{from_connect, from_drive, from_sync};
use crate::{ConnectionRoute, CoreError, FpModify, Secrets};

fn is_lower_hex_64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

#[tokio::test]
async fn s23_cancelled_download_returns_quickly_and_leaves_no_file() {
    let env = Env::new();
    let file = env.drive.add_file(&env.my_drive(), "big.bin", &[7; 4096]);
    env.drive.partial_download(100);
    let _never_released = env.drive.hold_next(Method::Download);
    let cancel = token();
    let progress = sink();
    let dest = env.dest_dir();
    let canceller = async {
        while env.drive.calls(Method::Download) == 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(env.dest_entries().len(), 1, "the partial file exists before the cancel");
        cancel.cancel();
    };

    let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(env.core.fetch_contents(file.as_str(), &dest, progress.as_ref(), &cancel), canceller)
    })
    .await
    .expect("fetch_contents returned within 1 second");

    assert_eq!(result.unwrap_err(), CoreError::Cancelled);
    assert!(env.dest_entries().is_empty());
}

#[tokio::test]
async fn s24_cancelled_upload_stores_nothing() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.list_into_store(&root);
    let content = env.local_file("c", b"content");
    let _never_released = env.drive.hold_next(Method::Upload);
    let cancel = token();
    let progress = sink();
    let canceller = async {
        while env.drive.calls(Method::Upload) == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };

    let (result, ()) = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(
            env.core.create_item(root.as_str(), "new.txt", false, Some(&content), 0, progress.as_ref(), &cancel),
            canceller
        )
    })
    .await
    .expect("create_item returned within 1 second");

    assert_eq!(result, Err(CoreError::Cancelled));
    assert_eq!(env.store().children(&root).unwrap(), Some(Vec::new()));
}

#[tokio::test]
async fn s25_one_expired_session_is_replaced_once() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.drive.fail_next(Method::List, DriveError::SessionExpired);

    let page = env.core.enumerate(root.as_str(), None).await;

    assert!(page.is_ok());
    assert_eq!(env.login.logins(), 2);
    assert_eq!(env.drive.calls(Method::List), 2);
}

#[tokio::test]
async fn s26_two_expired_sessions_give_not_authenticated() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.drive.fail_next(Method::List, DriveError::SessionExpired);
    env.drive.fail_next(Method::List, DriveError::SessionExpired);

    let page = env.core.enumerate(root.as_str(), None).await;

    assert_eq!(page, Err(CoreError::NotAuthenticated));
    assert_eq!(env.login.logins(), 2);
}

#[tokio::test]
async fn s27_without_secrets_only_the_store_answers() {
    let env = Env::with(Options { secrets: None, ..Options::default() });
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;

    let views = env.core.enumerate(ROOT_CONTAINER, None).await.unwrap();
    let fetched = env.core.fetch_contents(file.as_str(), &env.dest_dir(), sink().as_ref(), &token()).await;
    let listed = env.core.enumerate(root.as_str(), None).await;
    let signed_in = env.core.sign_in(None).await;

    assert_eq!(views.items.len(), 1);
    assert_eq!(fetched.unwrap_err(), CoreError::NotAuthenticated);
    assert_eq!(listed, Err(CoreError::NotAuthenticated));
    assert_eq!(signed_in, Err(CoreError::NotAuthenticated));
    assert_eq!(env.login.logins(), 0);
    assert_eq!(env.drive.total_calls(), 0);
}

#[derive(Debug, PartialEq)]
enum Kind {
    NotAuthenticated,
    OtpRequired,
    OtpInvalid,
    RelayConsentRequired,
    CertificateUntrusted(String),
    CertificateChanged(String, String),
    ServerUnreachable,
    NotFound,
    AnchorExpired,
    InvalidAnchor,
    Cancelled,
    QuotaExceeded,
    IllegalName,
    PermissionDenied,
    UploadLocked,
    Api(i64, String),
    Internal,
}

fn kind(e: CoreError) -> Kind {
    match e {
        CoreError::NotAuthenticated => Kind::NotAuthenticated,
        CoreError::OtpRequired => Kind::OtpRequired,
        CoreError::OtpInvalid => Kind::OtpInvalid,
        CoreError::RelayConsentRequired => Kind::RelayConsentRequired,
        CoreError::CertificateUntrusted { sha256 } => Kind::CertificateUntrusted(sha256),
        CoreError::CertificateChanged { expected, actual } => Kind::CertificateChanged(expected, actual),
        CoreError::ServerUnreachable { .. } => Kind::ServerUnreachable,
        CoreError::NotFound => Kind::NotFound,
        CoreError::AnchorExpired => Kind::AnchorExpired,
        CoreError::InvalidAnchor => Kind::InvalidAnchor,
        CoreError::Cancelled => Kind::Cancelled,
        CoreError::QuotaExceeded => Kind::QuotaExceeded,
        CoreError::IllegalName => Kind::IllegalName,
        CoreError::PermissionDenied => Kind::PermissionDenied,
        CoreError::UploadLocked => Kind::UploadLocked,
        CoreError::Api { code, api } => Kind::Api(code, api),
        CoreError::Internal { .. } => Kind::Internal,
        CoreError::NotAFile | CoreError::NotPermitted => panic!("no lower-layer error maps to {e:?}"),
    }
}

/// The spec's table, one arm per upstream variant; a new variant does not compile until it is listed.
fn expected_for_drive(e: &DriveError) -> Kind {
    match e {
        DriveError::InvalidCredentials | DriveError::OtpEnforced | DriveError::SessionExpired => Kind::NotAuthenticated,
        DriveError::OtpRequired => Kind::OtpRequired,
        DriveError::OtpInvalid => Kind::OtpInvalid,
        DriveError::NotFound => Kind::NotFound,
        DriveError::Network(_) => Kind::ServerUnreachable,
        DriveError::UploadLocked => Kind::UploadLocked,
        DriveError::QuotaExceeded => Kind::QuotaExceeded,
        DriveError::IllegalName => Kind::IllegalName,
        DriveError::PermissionDenied => Kind::PermissionDenied,
        DriveError::Cancelled => Kind::Cancelled,
        DriveError::Api { .. } => Kind::Api(1002, "SYNO.SynologyDrive.Files".into()),
        DriveError::UnsupportedVersion { .. } | DriveError::Journal(_) | DriveError::LocalIo(_) => Kind::Internal,
    }
}

fn expected_for_connect(e: &ConnectError) -> Kind {
    match e {
        ConnectError::RelayConsentRequired { .. } => Kind::RelayConsentRequired,
        ConnectError::CertificateUntrusted { .. } => Kind::CertificateUntrusted("ab".repeat(32)),
        ConnectError::CertificateChanged { .. } => Kind::CertificateChanged("01".repeat(32), "fe".repeat(32)),
        ConnectError::AliasNotFound
        | ConnectError::NasOffline
        | ConnectError::NasInfoNotFound
        | ConnectError::ServiceNotAllowed
        | ConnectError::ClientBanned
        | ConnectError::RelayDisabled
        | ConnectError::Violation
        | ConnectError::ClientTooOld
        | ConnectError::Unknown { .. }
        | ConnectError::TooManyRedirects
        | ConnectError::NoReachableCandidate { .. }
        | ConnectError::Network(_) => Kind::ServerUnreachable,
    }
}

fn expected_for_sync(e: &SyncError) -> Kind {
    match e {
        SyncError::AnchorExpired => Kind::AnchorExpired,
        SyncError::InvalidAnchor => Kind::InvalidAnchor,
        SyncError::Drive(_) => Kind::OtpRequired,
        SyncError::UnknownFolder(_) | SyncError::SchemaTooNew { .. } | SyncError::Corrupt(_) | SyncError::Db(_) => {
            Kind::Internal
        }
    }
}

fn all_drive_errors() -> Vec<DriveError> {
    vec![
        DriveError::InvalidCredentials,
        DriveError::OtpRequired,
        DriveError::OtpInvalid,
        DriveError::OtpEnforced,
        DriveError::NotFound,
        DriveError::SessionExpired,
        DriveError::UnsupportedVersion { api: "a".into(), method: "m".into(), required: 2, min: 0, max: 0 },
        DriveError::UploadLocked,
        DriveError::QuotaExceeded,
        DriveError::IllegalName,
        DriveError::PermissionDenied,
        DriveError::Api { code: 1002, api: "SYNO.SynologyDrive.Files".into(), method: "move".into() },
        DriveError::Network("reset".into()),
        DriveError::Cancelled,
        DriveError::Journal("j".into()),
        DriveError::LocalIo("io".into()),
    ]
}

fn all_connect_errors() -> Vec<ConnectError> {
    let attempt = vec![(Route::Relay, Url::parse("https://relay.example/").unwrap(), "no".to_owned())];
    vec![
        ConnectError::AliasNotFound,
        ConnectError::NasOffline,
        ConnectError::NasInfoNotFound,
        ConnectError::ServiceNotAllowed,
        ConnectError::ClientBanned,
        ConnectError::RelayDisabled,
        ConnectError::Violation,
        ConnectError::ClientTooOld,
        ConnectError::Unknown { errno: 9, suberrno: None },
        ConnectError::TooManyRedirects,
        ConnectError::NoReachableCandidate { attempts: attempt.clone() },
        ConnectError::RelayConsentRequired { attempts: attempt },
        ConnectError::CertificateUntrusted { sha256: [0xab; 32] },
        ConnectError::CertificateChanged { expected: [0x01; 32], actual: [0xfe; 32] },
        ConnectError::Network("refused".into()),
    ]
}

#[test]
fn s28_every_lower_layer_error_maps_as_the_table_says() {
    for e in all_drive_errors() {
        assert_eq!(kind(from_drive(&e, None)), expected_for_drive(&e), "DriveError::{e:?}");
    }
    for e in all_connect_errors() {
        assert_eq!(kind(from_connect(&e)), expected_for_connect(&e), "ConnectError::{e:?}");
    }
    let sync_errors = vec![
        SyncError::AnchorExpired,
        SyncError::InvalidAnchor,
        SyncError::UnknownFolder(FileId::new("f")),
        SyncError::SchemaTooNew { found: 9, supported: 1 },
        SyncError::Corrupt("c".into()),
        SyncError::Drive(DriveError::OtpRequired),
        SyncError::Db("d".into()),
    ];
    for e in sync_errors {
        assert_eq!(kind(from_sync(&e, None)), expected_for_sync(&e), "SyncError::{e:?}");
    }
}

fn nas_refusals() -> [(DriveError, CoreError); 4] {
    [
        (DriveError::QuotaExceeded, CoreError::QuotaExceeded),
        (DriveError::IllegalName, CoreError::IllegalName),
        (DriveError::PermissionDenied, CoreError::PermissionDenied),
        (DriveError::UploadLocked, CoreError::UploadLocked),
    ]
}

#[tokio::test]
async fn s61_a_refused_upload_reaches_the_caller_under_its_own_name() {
    for (refusal, expected) in nas_refusals() {
        let env = Env::new();
        let root = env.my_drive();
        env.sync().await;
        env.list_into_store(&root);
        let content = env.local_file("c", b"content");
        env.drive.fail_next(Method::Upload, refusal);

        let created =
            env.core.create_item(root.as_str(), "new.txt", false, Some(&content), 0, sink().as_ref(), &token()).await;

        assert_eq!(created, Err(expected));
        assert_eq!(env.drive.calls(Method::Upload), 1);
        assert_eq!(env.store().children(&root).unwrap(), Some(Vec::new()));
    }
}

#[tokio::test]
async fn s61_a_refused_name_leaves_the_stored_name() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;
    env.list_into_store(&root);
    env.drive.fail_next(Method::Rename, DriveError::IllegalName);
    let rename = FpModify { new_name: Some("b?.txt".into()), ..FpModify::default() };

    let renamed = env.core.modify_item(file.as_str(), &rename, None, 0, sink().as_ref(), &token()).await;

    assert_eq!(renamed, Err(CoreError::IllegalName));
    assert_eq!(env.store().item(&file).unwrap().map(|(item, _)| item.name), Some("a.txt".to_owned()));
}

#[test]
fn s62_a_recorded_connection_error_does_not_replace_a_nas_refusal() {
    let cause = ConnectError::RelayConsentRequired { attempts: Vec::new() };

    for (refusal, expected) in nas_refusals() {
        assert_eq!(from_drive(&refusal, Some(&cause)), expected);
    }
    assert_eq!(from_drive(&DriveError::Network("x".into()), Some(&cause)), CoreError::RelayConsentRequired);
}

#[tokio::test]
async fn s29_credentials_never_appear_in_debug_or_error_output() {
    let secrets =
        Secrets { password: "pw-SENTINEL".into(), device_name: Some("mac".into()), did: Some("did-SENTINEL".into()) };
    let env = Env::with(Options { secrets: Some(secrets.clone()), ..Options::default() });
    let mut outputs = vec![format!("{secrets:?}"), format!("{:?}", secrets.credentials("tester"))];
    for e in all_drive_errors() {
        env.login.next_result(Err(e));
        let error = env.core.sign_in(None).await.unwrap_err();
        outputs.push(format!("{error} {error:?}"));
    }
    env.login.next_result(Ok(Some(syno_drive::DeviceToken {
        device_name: "mac".into(),
        did: secrecy::SecretString::from("did-SENTINEL".to_owned()),
    })));
    let signed_in = env.core.sign_in(Some("123456".into())).await.unwrap();
    outputs.push(format!("{signed_in:?}"));
    for e in all_connect_errors() {
        let error = from_connect(&e);
        outputs.push(format!("{error} {error:?}"));
    }

    assert_eq!(env.login.logins(), all_drive_errors().len() + 1);
    for output in outputs {
        assert!(!output.contains("SENTINEL"), "leaked: {output}");
    }
}

#[tokio::test]
async fn s30_failed_transfers_are_not_retried_and_leave_nothing_behind() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.bin", &[1; 1000]);
    env.sync().await;
    env.list_into_store(&root);
    let stored = env.store().item(&file).unwrap();
    let anchor = env.core.current_anchor().unwrap();
    env.drive.partial_download(500);
    env.drive.fail_next(Method::Download, DriveError::Network("reset".into()));
    let content = env.local_file("up", b"up");
    env.drive.fail_next(Method::Upload, DriveError::Network("reset".into()));

    let fetched = env.core.fetch_contents(file.as_str(), &env.dest_dir(), sink().as_ref(), &token()).await;
    let created =
        env.core.create_item(root.as_str(), "up.txt", false, Some(&content), 0, sink().as_ref(), &token()).await;

    assert!(matches!(fetched, Err(CoreError::ServerUnreachable { .. })), "{fetched:?}");
    assert_eq!(env.drive.calls(Method::Download), 1);
    assert!(env.dest_entries().is_empty());
    assert_eq!(env.store().item(&file).unwrap(), stored);
    assert!(matches!(created, Err(CoreError::ServerUnreachable { .. })), "{created:?}");
    assert_eq!(env.drive.calls(Method::Upload), 1);
    assert_eq!(env.store().children(&root).unwrap().map(|c| c.len()), Some(1));
    assert_eq!(env.core.current_anchor().unwrap(), anchor);
}

#[tokio::test]
async fn s31_connection_errors_survive_the_transport_boundary() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    let enumerate_with = |cause: Option<ConnectError>| {
        env.connection.record(cause);
        env.drive.fail_next(Method::List, DriveError::Network("endpoint".into()));
        env.core.enumerate(root.as_str(), None)
    };

    let relay = enumerate_with(Some(ConnectError::RelayConsentRequired { attempts: Vec::new() })).await;
    let changed =
        enumerate_with(Some(ConnectError::CertificateChanged { expected: [0xAB; 32], actual: [0xCD; 32] })).await;
    let plain = enumerate_with(None).await;
    env.connection.record(Some(ConnectError::CertificateUntrusted { sha256: [0xEF; 32] }));
    env.login.next_result(Err(DriveError::Network("endpoint".into())));
    let untrusted_login = env.core.sign_in(None).await;
    env.connection.record(Some(ConnectError::RelayConsentRequired { attempts: Vec::new() }));
    env.login.next_result(Err(DriveError::Network("endpoint".into())));
    let relay_login = env.core.sign_in(None).await;

    assert_eq!(relay, Err(CoreError::RelayConsentRequired));
    assert_eq!(changed, Err(CoreError::CertificateChanged { expected: "ab".repeat(32), actual: "cd".repeat(32) }));
    assert!(matches!(plain, Err(CoreError::ServerUnreachable { .. })), "{plain:?}");
    match untrusted_login {
        Err(CoreError::CertificateUntrusted { sha256 }) => {
            assert!(is_lower_hex_64(&sha256));
            assert_eq!(sha256, "ef".repeat(32));
        }
        other => panic!("expected CertificateUntrusted, got {other:?}"),
    }
    assert_eq!(relay_login, Err(CoreError::RelayConsentRequired));
}

#[tokio::test]
async fn s39_folders_have_no_contents_to_fetch() {
    let env = Env::new();
    let root = env.my_drive();
    let stored_folder = env.fake().create_folder(&root, "stored");
    let parent = env.fake().create_folder(&root, "parent");
    let remote_folder = env.fake().create_folder(&parent, "remote");
    env.sync().await;
    env.list_into_store(&root);
    let env = &env;
    let fetch =
        |id: String| async move { env.core.fetch_contents(&id, &env.dest_dir(), sink().as_ref(), &token()).await };

    let stored = fetch(stored_folder.to_string()).await;
    let domain_root = fetch(ROOT_CONTAINER.to_owned()).await;
    let view_root = fetch(root.to_string()).await;
    let nas_calls = (env.drive.calls(Method::Get), env.drive.calls(Method::Download));
    let remote = fetch(remote_folder.to_string()).await;

    for result in [stored, domain_root, view_root, remote] {
        assert_eq!(result.unwrap_err(), CoreError::NotAFile);
    }
    assert_eq!(nas_calls, (0, 0));
    assert_eq!(env.drive.calls(Method::Download), 0);
    assert_eq!(env.drive.calls(Method::Get), 1);
}

#[tokio::test]
async fn s40_poll_summary_reports_every_route_under_its_own_name() {
    let routes = [
        (Route::LanSmartDns, ConnectionRoute::LanSmartDns),
        (Route::LanIp, ConnectionRoute::LanIp),
        (Route::Ddns, ConnectionRoute::Ddns),
        (Route::WanSmartDns, ConnectionRoute::WanSmartDns),
        (Route::WanIp, ConnectionRoute::WanIp),
        (Route::Relay, ConnectionRoute::Relay),
        (Route::Direct, ConnectionRoute::Direct),
    ];
    for (route, expected) in routes {
        let env = Env::new();
        env.sync().await;
        env.connection.use_route(route);

        let summary = env.core.poll_once().await.unwrap();

        assert_eq!(summary.route, Some(expected), "{route:?}");
    }
}

#[tokio::test]
async fn s40_each_poll_reports_only_its_own_route() {
    let env = Env::new();
    env.sync().await;

    env.connection.use_route(Route::Relay);
    let first = env.core.poll_once().await.unwrap();
    env.connection.use_route(Route::LanIp);
    let second = env.core.poll_once().await.unwrap();

    assert_eq!(first.route, Some(ConnectionRoute::Relay));
    assert_eq!(second.route, Some(ConnectionRoute::LanIp));
}

#[tokio::test]
async fn s40_poll_without_a_successful_endpoint_reports_no_route() {
    let env = Env::new();
    env.sync().await;
    env.connection.use_route(Route::Relay);
    let relayed = env.core.poll_once().await.unwrap();
    env.drive.send_requests_through(Arc::new(FakeConnection::default()));

    let unseen = env.core.poll_once().await.unwrap();

    assert_eq!(relayed.route, Some(ConnectionRoute::Relay));
    assert_eq!(unseen.route, None);
}
