use drive_model::{Capabilities, FileId};
use sync_core::ROOT_CONTAINER;

use super::fake::{Method, Outcome};
use super::{Env, Options, ids, sink, token};
use crate::{CoreError, FpCapabilities, FpModify};

fn all_capabilities() -> Capabilities {
    Capabilities {
        can_auto_lock: true,
        can_comment: true,
        can_delete: true,
        can_download: true,
        can_encrypt: true,
        can_lock: true,
        can_organize: true,
        can_preview: true,
        can_read: true,
        can_rename: true,
        can_share: true,
        can_sync: true,
        can_write: true,
    }
}

#[tokio::test]
async fn s15_view_roots_cannot_be_renamed_moved_or_deleted() {
    let env = Env::new();
    let root = env.my_drive();
    let folder = env.fake().create_folder(&root, "folder");
    let other = env.fake().create_folder(&root, "other");
    env.fake().set_capabilities(&root, all_capabilities());
    env.fake().set_capabilities(&folder, all_capabilities());
    env.sync().await;
    env.list_into_store(&root);
    let rename = FpModify { new_name: Some("Renamed".into()), ..FpModify::default() };
    let reparent = FpModify { new_parent: Some(other.to_string()), ..FpModify::default() };

    let renamed = env.core.modify_item(root.as_str(), &rename, None, 0, sink().as_ref(), &token()).await;
    let moved = env.core.modify_item(root.as_str(), &reparent, None, 0, sink().as_ref(), &token()).await;
    let deleted = env.core.delete_item(root.as_str(), &token()).await;

    assert_eq!(renamed, Err(CoreError::NotPermitted));
    assert_eq!(moved, Err(CoreError::NotPermitted));
    assert_eq!(deleted, Err(CoreError::NotPermitted));
    assert_eq!(env.drive.total_calls(), 0);
    let view = env.core.item(root.as_str()).await.unwrap().capabilities;
    assert!(!view.rename && !view.reparent && !view.delete);
    assert!(view.read && view.write && view.add_sub_items);
    let plain = env.core.item(folder.as_str()).await.unwrap().capabilities;
    assert!(plain.rename && plain.reparent && plain.delete);
}

#[tokio::test]
async fn s16_nothing_is_created_or_moved_into_the_domain_root() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;
    env.list_into_store(&root);
    let to_root = FpModify { new_parent: Some(ROOT_CONTAINER.into()), ..FpModify::default() };

    let created = env.core.create_item(ROOT_CONTAINER, "x", true, None, 0, sink().as_ref(), &token()).await;
    let moved = env.core.modify_item(file.as_str(), &to_root, None, 0, sink().as_ref(), &token()).await;

    assert_eq!(created, Err(CoreError::NotPermitted));
    assert_eq!(moved, Err(CoreError::NotPermitted));
    assert_eq!(env.drive.total_calls(), 0);
}

#[tokio::test]
async fn s17_move_onto_a_taken_name_returns_the_new_name() {
    let env = Env::new();
    let root = env.my_drive();
    let moving = env.drive.add_file(&root, "b.txt", b"mine");
    let dir = env.fake().create_folder(&root, "dir");
    env.drive.add_file(&dir, "b.txt", b"theirs");
    env.sync().await;
    env.list_into_store(&root);
    env.list_into_store(&dir);
    let changes = FpModify { new_parent: Some(dir.to_string()), ..FpModify::default() };

    let item = env.core.modify_item(moving.as_str(), &changes, None, 0, sink().as_ref(), &token()).await.unwrap();

    assert_ne!(item.name, "b.txt");
    assert_eq!(item.name, env.fake().item(&moving).unwrap().name);
    assert_eq!(item.parent_id, dir.as_str());
    let listed = env.core.enumerate(dir.as_str(), None).await.unwrap();
    let in_dir = listed.items.iter().find(|i| i.id == moving.as_str()).expect("moved item in dir");
    assert_eq!(in_dir.name, item.name);
}

#[tokio::test]
async fn s18_unknown_move_outcome_is_settled_by_get_and_a_failed_one_is_an_api_error() {
    let env = Env::new();
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    let b = env.drive.add_file(&root, "b.txt", b"b");
    let dir = env.fake().create_folder(&root, "dir");
    env.sync().await;
    env.list_into_store(&root);
    let to_dir = FpModify { new_parent: Some(dir.to_string()), ..FpModify::default() };

    env.drive.next_outcome(Method::MoveTo, Outcome::Unknown);
    let unknown = env.core.modify_item(a.as_str(), &to_dir, None, 0, sink().as_ref(), &token()).await.unwrap();
    env.drive.next_outcome(Method::MoveTo, Outcome::Failed(1002));
    let failed = env.core.modify_item(b.as_str(), &to_dir, None, 0, sink().as_ref(), &token()).await;

    assert_eq!(unknown.parent_id, dir.as_str());
    assert_eq!(failed, Err(CoreError::Api { code: 1002, api: "SYNO.SynologyDrive.Files".into() }));
    assert_eq!(env.fake().item(&b).unwrap().parent_id, root);
}

#[tokio::test]
async fn s19_deleting_a_gone_item_succeeds_and_a_refused_delete_keeps_the_item() {
    let env = Env::new();
    let root = env.my_drive();
    let gone = env.drive.add_file(&root, "gone.txt", b"g");
    let kept = env.drive.add_file(&root, "kept.txt", b"k");
    env.sync().await;
    env.list_into_store(&root);

    env.drive.fail_next(Method::Delete, drive_model::DriveError::NotFound);
    let first = env.core.delete_item(gone.as_str(), &token()).await;
    env.drive.next_outcome(Method::Delete, Outcome::Failed(1002));
    let second = env.core.delete_item(kept.as_str(), &token()).await;

    assert_eq!(first, Ok(()));
    assert!(env.store().item(&gone).unwrap().is_none());
    assert_eq!(second, Err(CoreError::Api { code: 1002, api: "SYNO.SynologyDrive.Files".into() }));
    assert!(env.store().item(&kept).unwrap().is_some());
}

#[tokio::test]
async fn s20_anchor_from_another_store_expires_and_a_short_one_is_invalid() {
    let env = Env::new();
    let mut foreign = env.core.current_anchor().unwrap();
    foreign[0] ^= 0xff;

    assert_eq!(env.core.changes_since(&foreign), Err(CoreError::AnchorExpired));
    assert_eq!(env.core.changes_since(&[0; 8]), Err(CoreError::InvalidAnchor));
}

#[tokio::test]
async fn s21_folder_outside_the_store_is_listed_each_time_and_not_stored() {
    let env = Env::with(Options { page_size: 2, ..Options::default() });
    let root = env.my_drive();
    let parent = env.fake().create_folder(&root, "parent");
    let folder = env.fake().create_folder(&parent, "F");
    let children: Vec<FileId> = ["c", "b", "a"].iter().map(|name| env.drive.add_file(&folder, name, b"x")).collect();
    env.sync().await;

    let first = env.core.enumerate(folder.as_str(), None).await.unwrap();
    let stored = env.store().children(&folder).unwrap();
    env.core.enumerate(folder.as_str(), None).await.unwrap();
    let missing = env.core.enumerate("no-such-folder", None).await;

    let mut expected: Vec<String> = children.iter().map(FileId::to_string).collect();
    expected.sort();
    let by_name: Vec<String> = env.fake().children(&folder).iter().map(|c| c.file_id.to_string()).collect();
    assert_ne!(by_name, expected, "the NAS order differs from file_id order");
    assert_eq!(ids(&first.items), expected);
    assert_eq!(first.next_page, None);
    assert_eq!(stored, None);
    assert_eq!(env.fake().list_calls(&folder), 2);
    assert_eq!(missing, Err(CoreError::NotFound));
}

#[tokio::test]
async fn s22_a_poll_in_one_process_reaches_the_other() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.list_into_store(&root);
    env.sync().await;
    let extension = env.second_core();
    let anchor = extension.current_anchor().unwrap();
    let new = env.drive.add_file(&root, "new.txt", b"n");

    env.core.poll_once().await.unwrap();

    let changes = extension.changes_since(&anchor).unwrap();
    assert!(changes.updated.iter().any(|i| i.id == new.as_str()));
}

#[tokio::test]
async fn s15_capabilities_map_field_by_field() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"a");
    let folder = env.fake().create_folder(&root, "dir");
    let organizable = env.fake().create_folder(&root, "organizable");
    env.fake().set_capabilities(
        &organizable,
        Capabilities { can_read: true, can_organize: true, can_delete: true, ..Capabilities::default() },
    );
    env.sync().await;
    env.list_into_store(&root);

    let file = env.core.item(file.as_str()).await.unwrap().capabilities;
    let folder = env.core.item(folder.as_str()).await.unwrap().capabilities;
    let organizable = env.core.item(organizable.as_str()).await.unwrap().capabilities;

    let expected_file =
        FpCapabilities { read: true, write: true, rename: true, reparent: false, delete: false, add_sub_items: false };
    assert_eq!(file, expected_file);
    assert_eq!(folder, FpCapabilities { add_sub_items: true, ..expected_file });
    let expected_organizable =
        FpCapabilities { read: true, write: false, rename: false, reparent: true, delete: true, add_sub_items: false };
    assert_eq!(organizable, expected_organizable);
}
