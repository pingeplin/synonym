//! Branches of `Core` that the S scenarios reach only on their happy side.

use drive_model::{DriveError, FileId};
use syno_connect::ConnectError;

use super::fake::{Method, Outcome};
use super::{Env, sink, token};
use crate::error::from_drive;
use crate::{CoreError, FpModify};

#[tokio::test]
async fn delete_with_an_unknown_outcome_counts_as_deleted() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;
    env.list_into_store(&root);
    env.drive.next_outcome(Method::Delete, Outcome::Unknown);

    let deleted = env.core.delete_item(file.as_str(), &token()).await;

    assert_eq!(deleted, Ok(()));
    assert!(env.store().item(&file).unwrap().is_none());
}

#[tokio::test]
async fn fetch_stores_the_item_it_downloaded() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"old");
    env.sync().await;
    env.list_into_store(&root);
    env.drive.replace_content(&file, b"newer content");

    env.core.fetch_contents(file.as_str(), &env.dest_dir(), sink().as_ref(), &token()).await.unwrap();

    let (stored, _) = env.store().item(&file).unwrap().unwrap();
    assert_eq!(stored.hash, env.fake().item(&file).unwrap().hash);
    assert_eq!(stored.size, 13);
}

#[tokio::test]
async fn folder_created_under_an_unlisted_parent_is_not_stored() {
    let env = Env::new();
    let root = env.my_drive();
    let parent = env.fake().create_folder(&root, "never-listed");
    env.sync().await;
    env.list_into_store(&root);

    let created = env.core.create_item(parent.as_str(), "new", true, None, 0, sink().as_ref(), &token()).await.unwrap();

    assert_eq!(created.parent_id, parent.as_str());
    assert!(env.store().item(&FileId::new(&created.id)).unwrap().is_none());
    assert_eq!(env.store().children(&parent).unwrap(), None);
}

#[tokio::test]
async fn refused_move_without_task_errors_is_api_code_zero() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    let dir = env.fake().create_folder(&root, "dir");
    env.sync().await;
    env.list_into_store(&root);
    env.drive.next_outcome(Method::MoveTo, Outcome::FailedWithoutErrors);
    let to_dir = FpModify { new_parent: Some(dir.to_string()), ..FpModify::default() };

    let moved = env.core.modify_item(file.as_str(), &to_dir, None, 0, sink().as_ref(), &token()).await;

    assert_eq!(moved, Err(CoreError::Api { code: 0, api: "SYNO.SynologyDrive.Files".into() }));
}

#[test]
fn a_recorded_connection_error_explains_only_network_errors() {
    let cause = ConnectError::RelayConsentRequired { attempts: Vec::new() };
    let api = DriveError::Api { code: 1002, api: "SYNO.SynologyDrive.Files".into(), method: "move".into() };

    assert_eq!(from_drive(&DriveError::Network("x".into()), Some(&cause)), CoreError::RelayConsentRequired);
    assert_eq!(from_drive(&DriveError::NotFound, Some(&cause)), CoreError::NotFound);
    assert_eq!(from_drive(&DriveError::OtpRequired, Some(&cause)), CoreError::OtpRequired);
    assert_eq!(from_drive(&api, Some(&cause)), CoreError::Api { code: 1002, api: "SYNO.SynologyDrive.Files".into() });
    assert!(matches!(from_drive(&DriveError::UploadLocked, Some(&cause)), CoreError::ServerUnreachable { .. }));
}
