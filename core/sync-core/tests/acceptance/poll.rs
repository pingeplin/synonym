use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use drive_model::FileId;
use sync_core::testing::{Call, FakeDrive};
use sync_core::{LocalMutation, ROOT_CONTAINER, SyncError};

use crate::support::{Env, dump, find, ids, sorted};

fn root_container() -> FileId {
    FileId::new(ROOT_CONTAINER)
}

#[tokio::test]
async fn s2_first_enumeration_is_stored_without_a_journal_row() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_file(&root, "a", "1");
    let b = env.fake.create_folder(&root, "b");
    let c = env.fake.create_file(&root, "c", "3");
    env.poll().await;
    let before = env.anchor();

    env.enumerate(&root);

    assert_eq!(ids(&env.store.children(&root).unwrap().unwrap()), sorted(vec![a, b.clone(), c]));
    assert_eq!(env.anchor(), before);
    assert_eq!(env.store.children(&b).unwrap(), None);
    let top = env.store.children(&root_container()).unwrap().unwrap();
    assert_eq!(ids(&top), vec![root]);
    assert_eq!(top[0].name, "My Drive");
    assert_eq!(top[0].parent_id, root_container());
}

#[tokio::test]
async fn s3_unchanged_drive_costs_one_request_per_view_plus_one() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    env.fake.create_file(&root, "f", "1");
    env.fake.create_file(&team, "g", "1");
    env.sync(&[&root, &team]).await;
    let before = env.anchor();

    let report = env.poll().await;

    assert_eq!(report.requests, 3);
    assert_eq!(report.journal_added, 0);
    assert_eq!(env.anchor(), before);
}

#[tokio::test]
async fn s4_deep_create_sends_only_the_new_file() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let b = env.fake.create_folder(&a, "b");
    let c = env.fake.create_folder(&b, "c");
    env.sync(&[&root, &a, &b, &c]).await;
    let before = env.anchor();

    let f = env.fake.create_file(&c, "f", "new");
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(ids(&changes.updated), vec![f]);
    assert!(changes.deleted.is_empty());
    env.assert_caught_up().await;
}

#[tokio::test]
async fn s5_modified_content_is_sent_with_the_new_hash() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "old");
    env.sync(&[&root]).await;
    let before = env.anchor();

    env.fake.modify(&f, "new");
    env.poll().await;

    let new_hash = env.fake.item(&f).unwrap().hash;
    assert!(find(&env.changes(before).updated, &f).is_some());
    let (_, version) = env.store.item(&f).unwrap().unwrap();
    assert_eq!(version.content, new_hash);
}

#[tokio::test]
async fn s5_new_content_with_the_same_size_and_modified_time_is_sent() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "aaaa");
    env.sync(&[&root]).await;
    let old = env.fake.item(&f).unwrap();
    let before = env.anchor();

    env.fake.upload_version(&f, "bbbb", old.modified_time);
    env.poll().await;

    let sent = find(&env.changes(before).updated, &f).cloned().unwrap();
    assert_eq!((sent.size, sent.modified_time), (old.size, old.modified_time));
    assert_ne!(sent.hash, old.hash);
}

#[tokio::test]
async fn same_content_with_a_new_modified_time_is_sent() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "same");
    env.sync(&[&root]).await;
    let old = env.fake.item(&f).unwrap();
    let before = env.anchor();

    env.fake.upload_version(&f, "same", old.modified_time + 60);
    env.poll().await;

    let sent = find(&env.changes(before).updated, &f).cloned().unwrap();
    assert_eq!((sent.size, &sent.hash), (old.size, &old.hash));
    assert_eq!(sent.modified_time, old.modified_time + 60);
}

#[tokio::test]
async fn stored_change_id_is_updated_so_a_later_change_elsewhere_skips_this_folder() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let c = env.fake.create_folder(&root, "c");
    env.sync(&[&root, &a, &c]).await;
    env.fake.create_file(&a, "first", "x");
    env.poll().await;
    let lists_of_a = env.fake.list_calls(&a);
    let before = env.anchor();

    let second = env.fake.create_file(&c, "second", "x");
    env.poll().await;

    assert_eq!(env.fake.list_calls(&a), lists_of_a);
    assert_eq!(ids(&env.changes(before).updated), vec![second]);
}

#[tokio::test]
async fn unenumerated_view_root_is_not_walked() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    let team = env.fake.add_team_folder("T");
    env.poll().await;

    env.fake.create_file(&team, "inside", "x");
    let report = env.poll().await;

    assert_eq!(env.fake.list_calls(&team), 0);
    assert_eq!(report.journal_added, 0);
}

#[tokio::test]
async fn s6_deleted_file_is_sent_as_deleted() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root]).await;
    let before = env.anchor();

    env.fake.delete(&f);
    env.poll().await;

    assert_eq!(env.changes(before).deleted, vec![f.clone()]);
    assert_eq!(env.store.item(&f).unwrap(), None);
}

#[tokio::test]
async fn s7_rename_keeps_the_file_id() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root]).await;
    let before = env.anchor();

    env.fake.rename(&f, "renamed");
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &f).unwrap().name, "renamed");
    assert!(changes.deleted.is_empty());
}

#[tokio::test]
async fn s8_move_between_listed_folders_is_an_update() {
    let env = Env::new();
    let root = env.root();
    let x = env.fake.create_folder(&root, "x");
    let y = env.fake.create_folder(&root, "y");
    let f = env.fake.create_file(&x, "f", "1");
    env.sync(&[&root, &x, &y]).await;
    let before = env.anchor();

    env.fake.move_to(&f, &y);
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &f).unwrap().parent_id, y);
    assert!(!changes.deleted.contains(&f));
}

#[tokio::test]
async fn s9_unlisted_subtree_is_not_walked() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let z = env.fake.create_folder(&a, "z");
    let deep = env.fake.create_folder(&z, "deep");
    env.sync(&[&root, &a]).await;

    env.fake.create_file(&deep, "new", "x");
    let report = env.poll().await;

    assert_eq!(env.fake.list_calls(&z), 0);
    assert_eq!(env.fake.list_calls(&deep), 0);
    assert!(env.fake.list_calls(&a) > 0, "the changed listed folder is walked");
    assert_eq!(report.journal_added, 0);
}

#[tokio::test]
async fn s10_unchanged_sibling_subtree_is_not_walked() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let c = env.fake.create_folder(&root, "c");
    env.sync(&[&root, &a, &c]).await;
    let lists_of_a = env.fake.list_calls(&a);
    let lists_of_c = env.fake.list_calls(&c);

    env.fake.create_file(&c, "new", "x");
    env.poll().await;

    assert_eq!(env.fake.list_calls(&a), lists_of_a);
    assert!(env.fake.list_calls(&c) > lists_of_c);
}

#[tokio::test]
async fn s11_team_folder_added_then_removed() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    let before = env.anchor();

    let team = env.fake.add_team_folder("T");
    let report = env.poll().await;

    assert_eq!(report.views_added, 1);
    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &team).unwrap().parent_id, root_container());

    let sub = env.fake.create_folder(&team, "sub");
    let inner = env.fake.create_file(&sub, "inner", "x");
    let top = env.fake.create_file(&team, "top", "x");
    env.sync(&[&team, &sub]).await;
    let before = env.anchor();

    env.fake.remove_view(&team);
    let report = env.poll().await;

    assert_eq!(report.views_removed, 1);
    assert_eq!(sorted(env.changes(before).deleted), sorted(vec![team.clone(), sub, inner, top]));
    assert_eq!(ids(&env.store.children(&root_container()).unwrap().unwrap()), vec![root]);
}

#[tokio::test]
async fn s12_own_upload_is_not_sent_again() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "old");
    env.sync(&[&root]).await;

    env.fake.modify(&f, "uploaded");
    env.store.apply_local_mutation(LocalMutation::Upserted(env.fake.item(&f).unwrap())).unwrap();
    let report = env.poll().await;

    assert_eq!(report.journal_added, 0);
    assert_eq!(env.stored_hash(&f), env.fake.item(&f).unwrap().hash);
}

#[tokio::test]
async fn s13_own_delete_is_not_sent_again() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root]).await;

    env.fake.delete(&f);
    env.store.apply_local_mutation(LocalMutation::Deleted(f.clone())).unwrap();
    let report = env.poll().await;

    assert_eq!(report.journal_added, 0);
    assert_eq!(env.store.item(&f).unwrap(), None);
}

#[tokio::test]
async fn s17_deleting_a_folder_deletes_its_stored_descendants() {
    let env = Env::new();
    let root = env.root();
    let d = env.fake.create_folder(&root, "d");
    let e = env.fake.create_folder(&d, "e");
    let g = env.fake.create_file(&e, "g", "x");
    env.sync(&[&root, &d, &e]).await;
    let before = env.anchor();

    env.fake.delete(&d);
    env.poll().await;

    assert_eq!(sorted(env.changes(before).deleted), sorted(vec![d.clone(), e.clone(), g.clone()]));
    for id in [&d, &e, &g] {
        assert_eq!(env.store.item(id).unwrap(), None);
    }
}

async fn tree_x_y_d_g() -> (Env, FileId, FileId, FileId, FileId) {
    let env = Env::new();
    let root = env.root();
    let x = env.fake.create_folder(&root, "x");
    let y = env.fake.create_folder(&root, "y");
    let d = env.fake.create_folder(&x, "d");
    let g = env.fake.create_file(&d, "g", "x");
    env.sync(&[&root, &x, &y, &d]).await;
    (env, x, y, d, g)
}

#[tokio::test]
async fn s18_remote_folder_move_keeps_its_children() {
    let (env, _x, y, d, g) = tree_x_y_d_g().await;
    let before = env.anchor();

    env.fake.move_to(&d, &y);
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, y);
    assert!(changes.deleted.is_empty());
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
}

#[tokio::test]
async fn s18_local_folder_move_keeps_its_children_and_tracking() {
    let (env, _x, y, d, g) = tree_x_y_d_g().await;

    env.fake.move_to(&d, &y);
    env.store.apply_local_mutation(LocalMutation::Upserted(env.fake.item(&d).unwrap())).unwrap();

    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
    assert_eq!(env.poll().await.journal_added, 0);
    let before = env.anchor();
    let h = env.fake.create_file(&d, "h", "x");
    env.poll().await;
    assert!(find(&env.changes(before).updated, &h).is_some());
}

#[tokio::test]
async fn s19_moving_out_of_and_back_into_tracked_folders() {
    let env = Env::new();
    let root = env.root();
    let x = env.fake.create_folder(&root, "x");
    let w = env.fake.create_folder(&root, "w");
    let f = env.fake.create_file(&x, "f", "x");
    env.sync(&[&root, &x]).await;
    let before = env.anchor();

    env.fake.move_to(&f, &w);
    env.poll().await;
    assert!(env.changes(before).deleted.contains(&f));

    let before = env.anchor();
    env.fake.move_to(&f, &x);
    env.poll().await;
    assert_eq!(find(&env.changes(before).updated, &f).unwrap().parent_id, x);
}

#[tokio::test]
async fn s20_large_folder_sends_only_the_new_child() {
    let env = Env::new();
    let root = env.root();
    let big = env.fake.create_folder(&root, "big");
    for i in 0..2500 {
        env.fake.create_file(&big, &format!("f{i:04}"), "x");
    }
    env.sync(&[&root, &big]).await;
    let before = env.anchor();

    let newest = env.fake.create_file(&big, "f2500", "x");
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(ids(&changes.updated), vec![newest]);
    assert!(changes.deleted.is_empty());
}

#[tokio::test]
async fn s22_several_changes_of_one_item_are_returned_once() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "v0");
    let g = env.fake.create_file(&root, "g", "v0");
    env.sync(&[&root]).await;
    let a = env.anchor();

    env.fake.modify(&f, "v1");
    env.poll().await;
    env.fake.modify(&f, "v2");
    env.poll().await;
    let changes = env.changes(a);
    let hits: Vec<_> = changes.updated.iter().filter(|i| i.file_id == f).collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].hash, env.fake.item(&f).unwrap().hash);

    let b = env.anchor();
    env.fake.modify(&g, "v1");
    env.poll().await;
    env.fake.delete(&g);
    env.poll().await;
    let changes = env.changes(b);
    assert!(find(&changes.updated, &g).is_none());
    assert_eq!(changes.deleted, vec![g]);
}

#[tokio::test]
async fn s25_network_error_mid_poll_leaves_the_database_untouched() {
    let env = Env::new();
    let root = env.root();
    let a = env.fake.create_folder(&root, "a");
    let b = env.fake.create_folder(&a, "b");
    let c = env.fake.create_folder(&b, "c");
    env.sync(&[&root, &a, &b, &c]).await;
    let before = env.anchor();
    let new = env.fake.create_file(&c, "new", "x");
    let db_before = dump(&env.path());
    env.fake.fail_call(env.fake.calls().len() + 4);

    let report = env.poll().await;

    assert_eq!(report.failed_views, vec![root.clone()]);
    assert_eq!(dump(&env.path()), db_before);
    let report = env.poll().await;
    assert!(report.failed_views.is_empty());
    assert!(find(&env.changes(before).updated, &new).is_some());
}

#[tokio::test]
async fn s25_a_failing_view_does_not_block_the_others() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    env.fake.move_view_to_front(&team);
    env.sync(&[&root, &team]).await;
    let before = env.anchor();
    let mine = env.fake.create_file(&root, "mine", "x");
    let theirs = env.fake.create_file(&team, "theirs", "x");
    env.fake.fail_next_list(&team);

    let report = env.poll().await;

    assert_eq!(report.failed_views, vec![team.clone()]);
    let changes = env.changes(before);
    assert!(find(&changes.updated, &mine).is_some());
    assert!(find(&changes.updated, &theirs).is_none());
    let report = env.poll().await;
    assert!(report.failed_views.is_empty());
    assert!(find(&env.changes(before).updated, &theirs).is_some());
}

#[tokio::test]
async fn s25_list_views_failure_is_an_error_and_writes_nothing() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    env.fake.create_file(&root, "new", "x");
    let db_before = dump(&env.path());
    env.fake.fail_call(env.fake.calls().len() + 1);

    let result = env.poller.poll_once().await;

    assert!(matches!(result, Err(SyncError::Drive(_))), "{result:?}");
    assert_eq!(dump(&env.path()), db_before);
}

#[tokio::test]
async fn a_permanently_failing_view_still_lets_other_views_upsert_and_delete() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    let doomed = env.fake.create_file(&root, "doomed", "x");
    env.sync(&[&root, &team]).await;
    let before = env.anchor();
    for _ in 0..3 {
        env.fake.fail_next_list(&team);
    }
    env.fake.create_file(&team, "theirs", "x");

    env.fake.delete(&doomed);
    let added = env.fake.create_file(&root, "added", "x");
    for _ in 0..2 {
        assert_eq!(env.poll().await.failed_views, vec![team.clone()]);
    }

    let changes = env.changes(before);
    assert!(find(&changes.updated, &added).is_some());
    assert_eq!(changes.deleted, vec![doomed]);
}

#[tokio::test]
async fn s34_team_folder_rename_updates_its_root_item() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    env.sync(&[&root, &team]).await;
    let before = env.anchor();

    env.fake.rename_view(&team, "T2");
    let report = env.poll().await;

    let root_item = find(&env.changes(before).updated, &team).cloned().unwrap();
    assert_eq!(root_item.name, "T2");
    assert_eq!(root_item.parent_id, root_container());
    assert_eq!((report.views_added, report.views_removed), (0, 0));
}

async fn cross_view_tree() -> (Env, FileId, FileId, FileId) {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    let x = env.fake.create_folder(&root, "x");
    let d = env.fake.create_folder(&x, "d");
    let g = env.fake.create_file(&d, "g", "x");
    env.sync(&[&root, &x, &d, &team]).await;
    (env, team, d, g)
}

#[tokio::test]
async fn s37_move_across_views_is_merged_into_an_update() {
    let (env, team, d, g) = cross_view_tree().await;
    let before = env.anchor();

    env.fake.cross_view_move(&d, &team);
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, team);
    assert!(!changes.deleted.contains(&d) && !changes.deleted.contains(&g));
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
}

#[tokio::test]
async fn s37_half_of_a_cross_view_move_is_not_written_alone() {
    let (env, team, d, g) = cross_view_tree().await;
    let before = env.anchor();

    env.fake.cross_view_move(&d, &team);
    env.fake.fail_next_list(&team);
    let report = env.poll().await;

    assert_eq!(report.failed_views, vec![team.clone()]);
    let changes = env.changes(before);
    assert!(find(&changes.updated, &d).is_none());
    assert!(!changes.deleted.contains(&d) && !changes.deleted.contains(&g));
    env.poll().await;
    let changes = env.changes(before);
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, team);
    assert!(changes.deleted.is_empty());
}

#[tokio::test]
async fn held_delete_is_written_on_the_fourth_poll_while_the_other_view_still_fails() {
    let (env, team, d, g) = cross_view_tree().await;
    let before = env.anchor();
    env.fake.cross_view_move(&d, &team);
    for _ in 0..4 {
        env.fake.fail_next_list(&team);
    }

    for poll in 1..=3 {
        assert_eq!(env.poll().await.failed_views, vec![team.clone()]);
        assert!(env.changes(before).deleted.is_empty(), "delete written on held poll {poll}");
    }
    env.poll().await;
    assert_eq!(sorted(env.changes(before).deleted), sorted(vec![d.clone(), g]));

    env.poll().await;
    assert_eq!(find(&env.changes(before).updated, &d).unwrap().parent_id, team);
}

#[tokio::test]
async fn recovery_within_three_held_polls_still_merges_into_a_move() {
    let (env, team, d, g) = cross_view_tree().await;
    let before = env.anchor();
    env.fake.cross_view_move(&d, &team);
    for _ in 0..3 {
        env.fake.fail_next_list(&team);
    }

    for _ in 0..3 {
        assert_eq!(env.poll().await.failed_views, vec![team.clone()]);
    }
    assert!(env.poll().await.failed_views.is_empty());

    let changes = env.changes(before);
    assert!(changes.deleted.is_empty());
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, team);
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
}

#[tokio::test]
async fn held_delete_of_a_move_into_an_unlisted_folder_is_written_when_the_failing_view_recovers() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    let x = env.fake.create_folder(&root, "x");
    let w = env.fake.create_folder(&root, "w");
    let f = env.fake.create_file(&x, "f", "x");
    env.sync(&[&root, &x, &team]).await;
    let before = env.anchor();
    env.fake.move_to(&f, &w);
    env.fake.create_file(&team, "busy", "x");
    env.fake.fail_next_list(&team);

    assert_eq!(env.poll().await.failed_views, vec![team.clone()]);
    assert!(env.changes(before).deleted.is_empty());
    assert!(env.poll().await.failed_views.is_empty());

    assert_eq!(env.changes(before).deleted, vec![f]);
}

#[tokio::test]
async fn cross_view_move_is_not_split_when_the_other_view_loses_the_optimistic_check() {
    let (env, team, d, g) = cross_view_tree().await;
    let before = env.anchor();
    env.fake.cross_view_move(&d, &team);
    let extension = sync_core::SyncStore::open(&env.path(), sync_core::StoreConfig::default()).unwrap();
    let hook_team = team.clone();
    env.poller.before_next_write(move || extension.record_enumeration(&hook_team, &[]).unwrap());

    env.poll().await;

    let changes = env.changes(before);
    assert!(!changes.deleted.contains(&d) && !changes.deleted.contains(&g));
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g.clone()]);
    env.poll().await;
    let changes = env.changes(before);
    assert!(changes.deleted.is_empty());
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, team);
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
}

#[tokio::test]
async fn folder_moved_to_another_view_out_of_a_deleted_folder_keeps_its_children() {
    let (env, team, d, g) = cross_view_tree().await;
    let x = env.fake.item(&d).unwrap().parent_id;
    let before = env.anchor();

    env.fake.cross_view_move(&d, &team);
    env.fake.delete(&x);
    env.poll().await;

    let changes = env.changes(before);
    assert_eq!(changes.deleted, vec![x]);
    assert_eq!(find(&changes.updated, &d).unwrap().parent_id, team);
    assert_eq!(ids(&env.store.children(&d).unwrap().unwrap()), vec![g]);
}

#[tokio::test]
async fn s38_change_during_listing_is_listed_again() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    env.fake.create_file(&folder, "a", "x");
    env.fake.create_file(&folder, "b", "x");
    env.sync(&[&root, &folder]).await;
    let before = env.anchor();
    let lists_before = env.fake.list_calls(&folder);
    let c = env.fake.create_file(&folder, "c", "x");
    let added = Arc::new(AtomicBool::new(false));
    let hook_folder = folder.clone();
    let flag = added.clone();
    env.fake.on_after_list(&folder, move |fake: &FakeDrive| {
        if !flag.swap(true, Ordering::SeqCst) {
            fake.create_file(&hook_folder, "d", "x");
        }
    });

    env.poll().await;

    assert_eq!(env.fake.list_calls(&folder) - lists_before, 2);
    let d = env.fake.children(&folder).into_iter().find(|i| i.name == "d").unwrap().file_id;
    let changes = env.changes(before);
    assert!(find(&changes.updated, &c).is_some());
    assert!(find(&changes.updated, &d).is_some());
    assert!(changes.deleted.is_empty());
}

#[tokio::test]
async fn s38_folder_changing_on_every_list_is_listed_twice_and_caught_up_next_poll() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    env.fake.create_file(&folder, "a", "x");
    env.sync(&[&root, &folder]).await;
    env.fake.create_file(&folder, "trigger", "x");
    let counter = Arc::new(AtomicUsize::new(0));
    let hook_folder = folder.clone();
    let n = counter.clone();
    env.fake.on_after_list(&folder, move |fake: &FakeDrive| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        fake.create_file(&hook_folder, &format!("busy{i}"), "x");
    });
    let lists_before = env.fake.list_calls(&folder);

    env.poll().await;

    assert_eq!(env.fake.list_calls(&folder) - lists_before, 2);
    env.fake.clear_after_list(&folder);
    let lists_before = env.fake.list_calls(&folder);
    env.poll().await;
    assert!(env.fake.list_calls(&folder) > lists_before);
    let stored = env.store.children(&folder).unwrap().unwrap();
    assert_eq!(ids(&stored), ids(&env.fake.children(&folder)));
}

#[tokio::test]
async fn reported_requests_include_failed_calls() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    env.fake.create_file(&root, "new", "x");
    env.fake.fail_call(env.fake.calls().len() + 3);

    let report = env.poll().await;

    assert_eq!(report.requests, 3);
    assert_eq!(env.fake.calls().last(), Some(&Call::List(root)));
}

#[test]
fn poll_and_reconcile_futures_are_send() {
    fn assert_send<T: Send>(_: &T) {}
    let env = Env::new();
    let poll = env.poller.poll_once();
    assert_send(&poll);
    let reconcile = env.poller.reconcile(std::time::SystemTime::UNIX_EPOCH);
    assert_send(&reconcile);
}
