use std::collections::BTreeSet;

use drive_model::FileId;
use sync_core::{ItemVersion, ROOT_CONTAINER};

use super::fake::Method;
use super::{Env, Options, ids, sink, token};
use crate::{FpModify, root_item};

#[tokio::test]
async fn s1_root_item_is_named_synonym_and_only_readable() {
    let env = Env::new();

    let root = root_item();

    assert_eq!(root.name, "Synonym");
    assert_eq!(root.id, ROOT_CONTAINER);
    assert_eq!(root.parent_id, ROOT_CONTAINER);
    assert!(root.is_folder);
    let c = root.capabilities;
    assert!(c.read);
    assert!(!(c.write || c.rename || c.reparent || c.delete || c.add_sub_items));
    assert_eq!(env.drive.total_calls(), 0);
    assert_eq!(env.login.logins(), 0);
}

#[tokio::test]
async fn s2_domain_root_lists_views_from_the_store() {
    let env = Env::new();
    env.fake().add_team_folder("T");
    env.sync().await;

    let page = env.core.enumerate(ROOT_CONTAINER, None).await.unwrap();

    let names: BTreeSet<String> = page.items.iter().map(|i| i.name.clone()).collect();
    assert_eq!(names, BTreeSet::from(["My Drive".to_owned(), "T".to_owned()]));
    assert!(page.items.iter().all(|i| i.parent_id == ROOT_CONTAINER));
    assert_eq!(env.drive.total_calls(), 0);
}

#[tokio::test]
async fn s3_first_listing_asks_the_nas_and_fills_the_store() {
    let env = Env::new();
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"aaaa");
    let b = env.drive.add_file(&root, "b.txt", b"bbbbbbbbbb");
    let c = env.fake().create_folder(&root, "c");
    env.sync().await;

    let page = env.core.enumerate(root.as_str(), None).await.unwrap();

    let sizes: Vec<(String, u64)> = page.items.iter().map(|i| (i.id.clone(), i.size)).collect();
    let expected: Vec<(String, u64)> =
        [&a, &b, &c].iter().map(|id| (id.to_string(), env.fake().item(id).unwrap().size)).collect();
    assert_eq!(sizes.iter().collect::<BTreeSet<_>>(), expected.iter().collect::<BTreeSet<_>>());
    assert_eq!(env.drive.calls(Method::List), 1);
    assert_eq!(env.store().children(&root).unwrap().map(|c| c.len()), Some(3));
}

#[tokio::test]
async fn s4_second_listing_is_answered_from_the_store() {
    let env = Env::new();
    let root = env.my_drive();
    for name in ["a", "b", "c"] {
        env.drive.add_file(&root, name, b"x");
    }
    env.sync().await;
    let first = env.core.enumerate(root.as_str(), None).await.unwrap();

    let second = env.core.enumerate(root.as_str(), None).await.unwrap();

    assert_eq!(second, first);
    assert_eq!(second.items.len(), 3);
    assert_eq!(env.drive.calls(Method::List), 1);
}

#[tokio::test]
async fn s5_item_from_the_store_carries_hash_and_metadata_versions() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"content");
    env.sync().await;
    env.core.enumerate(root.as_str(), None).await.unwrap();
    let calls = env.drive.total_calls();

    let item = env.core.item(file.as_str()).await.unwrap();

    let (stored, version) = env.store().item(&file).unwrap().unwrap();
    assert_eq!(item.content_version, stored.hash.as_bytes());
    assert_eq!(item.metadata_version, version.metadata.to_be_bytes());
    assert_eq!(env.drive.total_calls(), calls);
}

#[tokio::test]
async fn s6_item_missing_from_the_store_is_read_from_the_nas() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "remote.txt", b"remote");
    env.sync().await;

    let item = env.core.item(file.as_str()).await.unwrap();

    let remote = env.fake().item(&file).unwrap();
    assert_eq!(env.drive.calls(Method::Get), 1);
    assert_eq!((item.name.as_str(), item.size, item.parent_id.as_str()), ("remote.txt", 6, root.as_str()));
    assert_eq!(item.metadata_version, ItemVersion::of(&remote).metadata.to_be_bytes());
    assert_eq!(env.core.item("no-such-id").await, Err(crate::CoreError::NotFound));
}

#[tokio::test]
async fn s7_pages_cover_every_child_once_with_one_listing() {
    let env = Env::with(Options { page_size: 2, ..Options::default() });
    let root = env.my_drive();
    for n in 0..5 {
        env.drive.add_file(&root, &format!("f{n}"), b"x");
    }
    env.sync().await;

    let mut seen = Vec::new();
    let mut pages = 0;
    let mut next = None;
    for _ in 0..10 {
        let page = env.core.enumerate(root.as_str(), next.as_deref()).await.unwrap();
        pages += 1;
        seen.extend(ids(&page.items));
        next = page.next_page;
        if next.is_none() {
            break;
        }
    }

    assert_eq!(next, None, "paging did not end");
    assert_eq!(pages, 3);
    assert_eq!(seen.len(), 5);
    assert_eq!(seen.iter().collect::<BTreeSet<_>>().len(), 5);
    assert_eq!(env.drive.calls(Method::List), 1);
}

#[tokio::test]
async fn s8_fetch_writes_the_full_content_into_dest_dir() {
    let env = Env::new();
    let content: Vec<u8> = (0..3 * 1024 * 1024).map(|i| b'a' + (i % 23) as u8).collect();
    let file = env.drive.add_file(&env.my_drive(), "big.bin", &content);
    let progress = sink();

    let (item, path) =
        env.core.fetch_contents(file.as_str(), &env.dest_dir(), progress.as_ref(), &token()).await.unwrap();

    assert_eq!(path.parent(), Some(env.dest_dir().as_path()));
    assert_eq!(std::fs::read(&path).unwrap(), content);
    assert_eq!(item.size, 3 * 1024 * 1024);
    assert!(progress.updates().contains(&(content.len() as u64, content.len() as u64)));
}

#[tokio::test]
async fn s9_created_folder_and_file_reach_the_nas_and_the_store() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.core.enumerate(root.as_str(), None).await.unwrap();
    let hello = env.local_file("hello", b"hello");

    let folder = env.core.create_item(root.as_str(), "new", true, None, 0, sink().as_ref(), &token()).await.unwrap();
    let file = env
        .core
        .create_item(&folder.id, "a.txt", false, Some(&hello), 1_700_000_000, sink().as_ref(), &token())
        .await
        .unwrap();

    let folder_id = FileId::new(&folder.id);
    let file_id = FileId::new(&file.id);
    let remote_folder = env.fake().item(&folder_id).unwrap();
    let remote_file = env.fake().item(&file_id).unwrap();
    assert_eq!((remote_folder.name.as_str(), &remote_folder.parent_id), ("new", &root));
    assert_eq!((remote_file.name.as_str(), &remote_file.parent_id), ("a.txt", &folder_id));
    assert_eq!(env.drive.content(&file_id).unwrap(), b"hello");
    assert_eq!(remote_file.modified_time, 1_700_000_000);
    assert_eq!(folder.parent_id, root.as_str());
    assert_eq!(file.parent_id, folder.id);
    assert!(env.store().item(&folder_id).unwrap().is_some());
    assert!(env.store().item(&file_id).unwrap().is_some());
    let lists = env.drive.calls(Method::List);
    let inside = env.core.enumerate(&folder.id, None).await.unwrap();
    assert_eq!(ids(&inside.items), vec![file.id.clone()]);
    assert_eq!(env.drive.calls(Method::List), lists);
}

#[tokio::test]
async fn s10_new_content_keeps_the_id_and_changes_the_content_version() {
    let env = Env::new();
    let root = env.my_drive();
    let file = env.drive.add_file(&root, "a.txt", b"v1");
    env.sync().await;
    let before = env.core.enumerate(root.as_str(), None).await.unwrap().items.remove(0);
    let v2 = env.local_file("v2", b"v2");
    let changes = FpModify { content: true, ..FpModify::default() };

    let after = env.core.modify_item(file.as_str(), &changes, Some(&v2), 5, sink().as_ref(), &token()).await.unwrap();

    assert_eq!(env.drive.content(&file).unwrap(), b"v2");
    assert_eq!(after.id, file.as_str());
    assert_eq!(env.fake().children(&root).len(), 1);
    assert_ne!(after.content_version, before.content_version);
}

#[tokio::test]
async fn s11_rename_and_move_in_one_modify() {
    let env = Env::new();
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    let dir = env.fake().create_folder(&root, "dir");
    env.sync().await;
    env.core.enumerate(root.as_str(), None).await.unwrap();
    let changes = FpModify { new_parent: Some(dir.to_string()), new_name: Some("b.txt".into()), content: false };

    let item = env.core.modify_item(a.as_str(), &changes, None, 0, sink().as_ref(), &token()).await.unwrap();

    let remote = env.fake().item(&a).unwrap();
    assert_eq!((&remote.parent_id, remote.name.as_str()), (&dir, "b.txt"));
    assert_eq!((item.parent_id.as_str(), item.name.as_str()), (dir.as_str(), "b.txt"));
    assert_eq!(env.drive.calls(Method::MoveTo), 1);
    assert_eq!(env.drive.calls(Method::Rename), 1);
}

#[tokio::test]
async fn s12_delete_sends_to_the_recycle_bin_without_a_journal_row() {
    let env = Env::new();
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    env.sync().await;
    env.core.enumerate(root.as_str(), None).await.unwrap();
    let anchor = env.core.current_anchor().unwrap();

    env.core.delete_item(a.as_str(), &token()).await.unwrap();

    assert_eq!(env.drive.calls(Method::Delete), 1);
    assert!(env.fake().item(&a).is_none());
    assert!(env.store().item(&a).unwrap().is_none());
    assert_eq!(env.core.current_anchor().unwrap(), anchor);
}

#[tokio::test]
async fn s13_poll_once_journals_remote_changes_for_changes_since() {
    let env = Env::new();
    let root = env.my_drive();
    env.sync().await;
    env.list_into_store(&root);
    env.sync().await;
    let anchor = env.core.current_anchor().unwrap();
    let new = env.drive.add_file(&root, "remote.txt", b"remote");

    let summary = env.core.poll_once().await.unwrap();

    let changes = env.core.changes_since(&anchor).unwrap();
    assert!(summary.journal_added >= 1);
    let updated = changes.updated.iter().find(|i| i.id == new.as_str()).expect("new file in updated");
    assert_eq!(updated.name, "remote.txt");
    assert_eq!(changes.next_anchor.len(), 16);
    assert_eq!(changes.next_anchor, env.core.current_anchor().unwrap());
}

#[tokio::test]
async fn s14_working_set_is_every_stored_item() {
    let env = Env::with(Options { page_size: 2, ..Options::default() });
    let root = env.my_drive();
    let team = env.fake().add_team_folder("T");
    let a = env.drive.add_file(&root, "a", b"a");
    let b = env.drive.add_file(&root, "b", b"b");
    let sub = env.fake().create_folder(&root, "sub");
    env.drive.add_file(&sub, "unlisted", b"x");
    env.sync().await;
    env.core.enumerate(root.as_str(), None).await.unwrap();

    let mut seen = BTreeSet::new();
    let mut next = None;
    for _ in 0..10 {
        let page = env.core.enumerate_working_set(next.as_deref()).unwrap();
        seen.extend(ids(&page.items));
        next = page.next_page;
        if next.is_none() {
            break;
        }
    }

    assert_eq!(next, None, "paging did not end");
    let expected: BTreeSet<String> = [&root, &team, &a, &b, &sub].iter().map(|id| id.to_string()).collect();
    assert_eq!(seen, expected);
}
