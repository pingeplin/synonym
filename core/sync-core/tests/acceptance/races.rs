use drive_model::{Capabilities, FileId, Item};
use sync_core::{LocalMutation, StoreConfig, SyncError, SyncStore};

use crate::support::{Env, find, ids, sorted, spawn_child, wait_ok};

#[tokio::test]
async fn s26_store_change_between_compare_and_write_skips_the_view() {
    let env = Env::new();
    let root = env.root();
    let x = env.fake.create_folder(&root, "x");
    let y = env.fake.create_folder(&root, "y");
    let f = env.fake.create_file(&x, "f", "x");
    env.sync(&[&root, &x, &y]).await;
    let g = env.fake.create_file(&y, "g", "x");
    let before = env.anchor();
    let other = SyncStore::open(&env.path(), StoreConfig::default()).unwrap();
    let local = env.fake.item(&f).unwrap();
    env.poller.before_next_write(move || {
        other.apply_local_mutation(LocalMutation::Upserted(local)).unwrap();
    });

    let report = env.poll().await;

    assert_eq!(report.journal_added, 0);
    assert_eq!(env.anchor(), before);
    assert!(find(&env.store.children(&y).unwrap().unwrap(), &g).is_none());
    env.poll().await;
    assert!(find(&env.changes(before).updated, &g).is_some());
}

#[tokio::test]
async fn s30_metadata_follows_each_visible_field_and_ignores_change_id() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    let other = env.fake.create_folder(&root, "G");
    let f = env.fake.create_file(&folder, "f", "x");
    env.sync(&[&root, &folder, &other]).await;
    let metadata = |env: &Env| env.store.item(&f).unwrap().unwrap().1.metadata;
    let edits: [fn(&mut Item); 5] = [
        |i| i.name = "renamed".into(),
        |i| i.size += 1,
        |i| i.hash = "other-hash".into(),
        |i| i.modified_time += 1,
        |i| i.capabilities = Capabilities { can_share: !i.capabilities.can_share, ..i.capabilities },
    ];
    let mut current = env.fake.item(&f).unwrap();
    for (n, edit) in edits.iter().enumerate() {
        let previous = metadata(&env);
        edit(&mut current);
        env.store.record_enumeration(&folder, &[current.clone()]).unwrap();
        assert_ne!(metadata(&env), previous, "visible field #{n} did not change metadata");
    }

    env.enumerate(&folder);
    let previous = metadata(&env);
    env.fake.move_to(&f, &other);
    env.poll().await;
    assert_ne!(metadata(&env), previous, "parent_id did not change metadata");

    let previous = metadata(&env);
    let moved = env.fake.item(&f).unwrap();
    let bumped = Item { change_id: moved.change_id + 1000, ..moved };
    env.store.record_enumeration(&other, std::slice::from_ref(&bumped)).unwrap();
    let (stored, version) = env.store.item(&f).unwrap().unwrap();
    assert_eq!(stored.change_id, bumped.change_id);
    assert_eq!(version.metadata, previous);

    let out = env.dir.path().join("metadata.txt");
    wait_ok(spawn_child(
        "metadata",
        &[
            ("SYNC_CORE_DB", env.path().display().to_string()),
            ("SYNC_CORE_ITEM", f.to_string()),
            ("SYNC_CORE_OUT", out.display().to_string()),
        ],
    ));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), version.metadata.to_string());
}

#[tokio::test]
async fn s31_enumeration_older_than_a_poll_is_listed_again() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let folder = env.fake.create_folder(&a, "F");
    env.sync(&[&root, &a]).await;

    let stale = env.fake.children(&folder);
    let g = env.fake.create_file(&folder, "g", "x");
    env.poll().await;
    env.store.record_enumeration(&folder, &stale).unwrap();
    let after_enumeration = env.anchor();
    env.poll().await;

    assert!(find(&env.changes(after_enumeration).updated, &g).is_some());
    assert!(find(&env.store.children(&folder).unwrap().unwrap(), &g).is_some());
}

#[tokio::test]
async fn s32_local_mutation_older_than_a_poll_is_corrected() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "v0");
    env.sync(&[&root]).await;

    env.fake.modify(&f, "v1-ours");
    let v1 = env.fake.item(&f).unwrap();
    env.fake.modify(&f, "v2-theirs");
    let v2 = env.fake.item(&f).unwrap();
    env.poll().await;
    env.store.apply_local_mutation(LocalMutation::Upserted(v1)).unwrap();
    let after_mutation = env.anchor();
    env.poll().await;

    assert_eq!(env.stored_hash(&f), v2.hash);
    assert_eq!(find(&env.changes(after_mutation).updated, &f).unwrap().hash, v2.hash);
}

#[tokio::test]
async fn s33_re_enumeration_replaces_children_and_unknown_folders_are_refused() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    let a = env.fake.create_folder(&folder, "a");
    let x = env.fake.create_file(&a, "x", "x");
    let b = env.fake.create_file(&folder, "b", "x");
    env.sync(&[&root, &folder, &a]).await;
    let c = env.fake.create_file(&folder, "c", "x");
    let before = env.anchor();

    let new_children = [env.fake.item(&b).unwrap(), env.fake.item(&c).unwrap()];
    env.store.record_enumeration(&folder, &new_children).unwrap();

    assert_eq!(ids(&env.store.children(&folder).unwrap().unwrap()), sorted(vec![b, c]));
    assert_eq!(env.store.item(&a).unwrap(), None);
    assert_eq!(env.store.item(&x).unwrap(), None);
    assert_eq!(env.anchor(), before);

    let children_before = env.store.children(&folder).unwrap();
    let unknown = FileId::new("never-stored");
    let result = env.store.record_enumeration(&unknown, &new_children);
    assert_eq!(result, Err(SyncError::UnknownFolder(unknown)));
    assert_eq!(env.anchor(), before);
    assert_eq!(env.store.children(&folder).unwrap(), children_before);
}

#[tokio::test]
async fn re_enumeration_with_a_newer_child_folder_change_id_still_finds_its_changes() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let b = env.fake.create_folder(&a, "b");
    let f = env.fake.create_file(&b, "f", "v0");
    env.sync(&[&root, &a, &b]).await;
    let before = env.anchor();

    env.fake.modify(&f, "v1");
    env.enumerate(&a);
    env.poll().await;

    assert_eq!(find(&env.changes(before).updated, &f).unwrap().hash, env.fake.item(&f).unwrap().hash);
}

#[tokio::test]
async fn local_rename_of_a_listed_folder_still_finds_earlier_remote_changes_inside_it() {
    let env = Env::new();
    let root = env.root();
    let d = env.fake.create_folder(&root, "d");
    env.sync(&[&root, &d]).await;
    let before = env.anchor();

    let theirs = env.fake.create_file(&d, "theirs", "x");
    env.fake.rename(&d, "renamed");
    env.store.apply_local_mutation(LocalMutation::Upserted(env.fake.item(&d).unwrap())).unwrap();
    env.poll().await;

    assert!(find(&env.changes(before).updated, &theirs).is_some());
}

#[tokio::test]
async fn folder_marked_for_relist_inside_a_moved_folder_is_listed_in_the_same_poll() {
    let env = Env::new();
    let root = env.root();
    let dest = env.fake.create_folder(&root, "dest");
    let moved = env.fake.create_folder(&root, "moved");
    let inner = env.fake.create_folder(&moved, "inner");
    env.sync(&[&root, &dest, &moved, &inner]).await;

    env.fake.move_to(&moved, &dest);
    let late = env.fake.create_file(&inner, "late", "x");
    env.enumerate(&moved);
    env.poll().await;

    assert!(find(&env.store.children(&inner).unwrap().unwrap(), &late).is_some());
}

#[tokio::test]
async fn deleted_folder_marked_for_relist_does_not_fail_its_view() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    let child = env.fake.create_folder(&folder, "child");
    env.sync(&[&root, &folder, &child]).await;
    let before = env.anchor();

    env.enumerate(&child);
    env.fake.delete(&child);
    env.enumerate(&root);
    let report = env.poll().await;

    assert!(report.failed_views.is_empty(), "{report:?}");
    assert_eq!(env.changes(before).deleted, vec![child]);
}

#[tokio::test]
async fn local_move_into_an_unlisted_folder_removes_the_item_and_its_subtree() {
    let env = Env::new();
    let root = env.root();
    let x = env.fake.create_folder(&root, "x");
    let w = env.fake.create_folder(&root, "w");
    let d = env.fake.create_folder(&x, "d");
    let g = env.fake.create_file(&d, "g", "x");
    env.sync(&[&root, &x, &d]).await;

    env.fake.move_to(&d, &w);
    env.store.apply_local_mutation(LocalMutation::Upserted(env.fake.item(&d).unwrap())).unwrap();

    assert_eq!(env.store.item(&d).unwrap(), None);
    assert_eq!(env.store.item(&g).unwrap(), None);
    assert!(find(&env.store.children(&x).unwrap().unwrap(), &d).is_none());
    assert_eq!(env.poll().await.journal_added, 0);
}

#[tokio::test]
async fn record_enumeration_keeps_a_former_grandchild_that_is_now_a_child() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    let a = env.fake.create_folder(&folder, "a");
    let sub = env.fake.create_folder(&a, "sub");
    let deep = env.fake.create_file(&sub, "deep", "x");
    env.sync(&[&root, &folder, &a, &sub]).await;

    env.fake.move_to(&sub, &folder);
    env.fake.delete(&a);
    env.enumerate(&folder);

    assert_eq!(ids(&env.store.children(&folder).unwrap().unwrap()), vec![sub.clone()]);
    assert_eq!(ids(&env.store.children(&sub).unwrap().unwrap()), vec![deep]);
}
