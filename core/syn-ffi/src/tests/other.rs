use std::num::NonZeroU32;
use std::time::Duration;

use drive_model::DriveError;
use secrecy::{ExposeSecret, SecretString};
use sync_core::{ROOT_CONTAINER, StoreConfig};
use syno_connect::RelayPolicy;
use syno_drive::DeviceToken;

use super::fake::Method;
use super::{Env, Options, sink, token};
use crate::{ConnectTarget, CoreConfig, CoreError, FpModify, RelayChoice, SignInResult, SynCore, root_item};

#[tokio::test]
async fn s32_domain_root_item_is_the_root_item() {
    let env = Env::new();
    env.sync().await;

    let item = env.core.item(ROOT_CONTAINER).await.unwrap();

    assert_eq!(item, root_item());
    assert_eq!(item.name, "Synonym");
    assert_eq!(env.drive.total_calls(), 0);
}

#[tokio::test]
async fn s33_otp_sign_in_keeps_the_session_and_the_device_token() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.login.next_result(Err(DriveError::OtpRequired));
    env.login.next_result(Ok(Some(DeviceToken {
        device_name: "Synonym".into(),
        did: SecretString::from("did-1".to_owned()),
    })));

    let without_otp = env.core.sign_in(None).await;
    let with_otp = env.core.sign_in(Some("123456".into())).await.unwrap();
    let logins = env.login.logins();
    env.core.enumerate(root.as_str(), None).await.unwrap();
    let logins_after_listing = env.login.logins();
    let sub = env.fake().create_folder(&root, "sub");
    env.drive.fail_next(Method::List, DriveError::SessionExpired);
    env.core.enumerate(sub.as_str(), None).await.unwrap();

    assert_eq!(without_otp, Err(CoreError::OtpRequired));
    assert_eq!(with_otp, SignInResult { device_name: Some("Synonym".into()), did: Some("did-1".into()) });
    assert_eq!(env.login.calls()[1].otp.as_deref(), Some("123456"));
    assert_eq!(logins_after_listing, logins);
    let relogin = env.login.calls().last().cloned().unwrap();
    assert_eq!(env.login.logins(), logins + 1);
    assert_eq!(relogin.otp, None);
    let device = relogin.credentials.device.expect("device token used for the re-login");
    assert_eq!(device.did.expose_secret(), "did-1");
}

#[tokio::test]
async fn s34_shutdown_logs_out_once() {
    let env = Env::new();
    env.core.sign_in(None).await.unwrap();

    env.core.shutdown().await;

    assert_eq!(env.login.logouts(), 1);
}

#[tokio::test(start_paused = true)]
async fn s34_shutdown_gives_up_on_a_stuck_logout_after_two_seconds() {
    let env = Env::new();
    env.core.sign_in(None).await.unwrap();
    env.login.hang_logout();
    let started = tokio::time::Instant::now();

    env.core.shutdown().await;

    let waited = started.elapsed();
    assert!(waited >= Duration::from_secs(2) && waited <= Duration::from_millis(2500), "{waited:?}");
    assert_eq!(env.login.logouts(), 1);
}

#[tokio::test(start_paused = true)]
async fn s34_shutdown_without_a_session_returns_at_once() {
    let env = Env::new();
    let started = tokio::time::Instant::now();

    env.core.shutdown().await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(env.login.logouts(), 0);
}

#[tokio::test]
async fn s35_reconcile_runs_when_due_and_not_again_right_after() {
    let env = Env::new();
    env.sync().await;

    let first = env.core.reconcile_if_due().await.unwrap();
    let calls = env.drive.total_calls();
    let second = env.core.reconcile_if_due().await.unwrap();

    assert_eq!(first, Some(0));
    assert_eq!(second, None);
    assert_eq!(env.drive.total_calls(), calls);
}

#[tokio::test]
async fn s35_reconcile_counts_a_change_that_polling_missed() {
    let config = StoreConfig { reconcile_interval: Duration::ZERO, journal_retention: NonZeroU32::new(100).unwrap() };
    let env = Env::with(Options { store_config: config, ..Options::default() });
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"before");
    env.sync().await;
    env.list_into_store(&root);
    env.sync().await;
    assert_eq!(env.core.reconcile_if_due().await.unwrap(), Some(0));
    env.fake().silent_edit(&file, "after, without a change_id");

    let found = env.core.reconcile_if_due().await.unwrap();

    assert_eq!(found, Some(1));
}

#[tokio::test]
async fn s36_page_tokens_are_eight_byte_offsets() {
    let env = Env::new();
    let root = env.my_drive();
    for n in 0..3 {
        env.drive.add_file(&root, &format!("f{n}"), b"x");
    }
    env.sync().await;

    let short = env.core.enumerate(root.as_str(), Some(&[0, 0, 1])).await;
    let past_end = env.core.enumerate(root.as_str(), Some(&3u64.to_be_bytes())).await.unwrap();

    assert!(matches!(short, Err(CoreError::Internal { .. })), "{short:?}");
    assert!(past_end.items.is_empty());
    assert_eq!(past_end.next_page, None);
}

#[tokio::test]
async fn s37_a_modify_without_name_parent_or_content_changes_does_not_write() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;
    env.list_into_store(&root);

    let modified =
        env.core.modify_item(file.as_str(), &FpModify::default(), None, 0, sink().as_ref(), &token()).await.unwrap();

    assert_eq!(modified, env.core.item(file.as_str()).await.unwrap());
    assert_eq!(modified.name, "a.txt");
    assert_eq!(env.drive.total_calls(), 0);
}

fn config(dir: &tempfile::TempDir, trusted_sha256: Option<String>) -> CoreConfig {
    CoreConfig {
        target: ConnectTarget::Direct { host: "nas.example".into(), port: 5001, trusted_sha256 },
        account: "tester".into(),
        store_path: dir.path().join("store/sync.sqlite").to_string_lossy().into_owned(),
        relay_policy: RelayChoice::Ask,
        page_size: 500,
        relay_file: None,
    }
}

#[test]
fn s38_constructor_checks_the_pin_and_needs_no_runtime() {
    let dir = tempfile::tempdir().unwrap();
    assert!(tokio::runtime::Handle::try_current().is_err());

    let bad = SynCore::new(config(&dir, Some("xyz".into())), None);
    let good = SynCore::new(config(&dir, Some("AB".repeat(32))), None);

    assert!(matches!(bad, Err(CoreError::Internal { .. })));
    assert!(good.is_ok());
}

#[tokio::test]
async fn relay_choice_and_network_change_reach_the_connection() {
    let env = Env::new();

    env.core.set_relay_policy(RelayChoice::Allow);
    env.core.set_relay_policy(RelayChoice::Deny);
    env.core.set_relay_policy(RelayChoice::Ask);
    env.core.network_changed();

    assert_eq!(env.connection.policies(), vec![RelayPolicy::Allow, RelayPolicy::Deny, RelayPolicy::Ask]);
    assert_eq!(env.connection.network_changes(), 1);
}
