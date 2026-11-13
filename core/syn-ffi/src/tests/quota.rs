use drive_model::{DriveError, Quota};

use super::fake::Method;
use super::{Env, Options};
use crate::error::from_drive;
use crate::{CoreError, StorageQuota};

#[tokio::test]
async fn s59_storage_quota_logs_in_and_returns_the_quota() {
    let env = Env::new();
    env.drive.set_quota(Some(Quota { quota_mb: 4096, used_mb: 1024 }));

    let quota = env.core.storage_quota().await;

    assert_eq!(quota, Ok(Some(StorageQuota { quota_mb: 4096, used_mb: 1024 })));
    assert_eq!(env.login.logins(), 1);
    assert_eq!(env.drive.calls(Method::Quota), 1);
    assert_eq!(env.drive.total_calls(), 1);
}

#[tokio::test]
async fn s59_storage_quota_is_none_when_the_nas_reports_none() {
    let env = Env::new();

    let quota = env.core.storage_quota().await;

    assert_eq!(quota, Ok(None));
    assert_eq!(env.drive.calls(Method::Quota), 1);
}

#[tokio::test]
async fn s60_storage_quota_maps_an_api_error_like_other_calls() {
    let env = Env::new();
    let error = DriveError::Api { code: 9999, api: "SYNO.SynologyDrive.Info".into(), method: "quota".into() };
    env.drive.fail_next(Method::Quota, error.clone());

    let quota = env.core.storage_quota().await;

    assert_eq!(quota, Err(from_drive(&error, None)));
    assert_eq!(quota, Err(CoreError::Api { code: 9999, api: "SYNO.SynologyDrive.Info".into() }));
    assert_eq!(env.drive.calls(Method::Quota), 1);
}

#[tokio::test]
async fn s60_storage_quota_replaces_an_expired_session_once() {
    let env = Env::new();
    env.drive.set_quota(Some(Quota { quota_mb: 0, used_mb: 300 }));
    env.drive.fail_next(Method::Quota, DriveError::SessionExpired);

    let quota = env.core.storage_quota().await;

    assert_eq!(quota, Ok(Some(StorageQuota { quota_mb: 0, used_mb: 300 })));
    assert_eq!(env.login.logins(), 2);
    assert_eq!(env.drive.calls(Method::Quota), 2);
}

#[tokio::test]
async fn s60_storage_quota_without_a_password_is_not_authenticated() {
    let env = Env::with(Options { secrets: None, ..Options::default() });
    env.drive.set_quota(Some(Quota { quota_mb: 4096, used_mb: 1024 }));

    let quota = env.core.storage_quota().await;

    assert_eq!(quota, Err(CoreError::NotAuthenticated));
    assert_eq!(env.drive.calls(Method::Quota), 0);
}
