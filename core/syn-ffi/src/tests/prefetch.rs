//! S41–S58: next-level folder prefetch. Unless a test says otherwise the store is synced, the
//! `Core` has signed in once, and My Drive holds folders `A` and `B` (2 files each) and 1 file.
//!
//! The tests run on tokio's current-thread runtime: a background `list` runs only while the test
//! awaits, so "the foreground `list` ended before the background ones started" is not a race.

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use drive_model::{DriveError, FileId};
use sync_core::ROOT_CONTAINER;
use uniffi::deps::async_compat::Compat;

use super::fake::Method;
use super::{Env, Options, ids, sink, token};
use crate::prefetch::PrefetchConfig;
use crate::{CoreError, FpModify, FpPage};

const FOREGROUND_LIMIT: Duration = Duration::from_secs(1);
const IDLE_LIMIT: Duration = Duration::from_secs(5);

struct Tree {
    a: FileId,
    b: FileId,
    file: FileId,
}

fn env_with(prefetch: PrefetchConfig) -> Env {
    Env::with(Options { prefetch, ..Options::default() })
}

fn folder_with_files(env: &Env, parent: &FileId, name: &str, files: usize) -> FileId {
    let folder = env.fake().create_folder(parent, name);
    for n in 0..files {
        env.drive.add_file(&folder, &format!("{name}-{n}.txt"), "x".repeat(n + 1).as_bytes());
    }
    folder
}

fn standard_tree(env: &Env) -> Tree {
    let root = env.my_drive();
    let a = folder_with_files(env, &root, "A", 2);
    let b = folder_with_files(env, &root, "B", 2);
    let file = env.drive.add_file(&root, "f.txt", b"f");
    Tree { a, b, file }
}

async fn sync_and_sign_in(env: &Env) {
    env.sync().await;
    env.core.sign_in(None).await.unwrap();
    assert_eq!(env.login.logins(), 1);
}

async fn enumerate(env: &Env, folder: &FileId) -> FpPage {
    env.core.enumerate(folder.as_str(), None).await.unwrap()
}

/// "等待": every scheduled background `list` has ended.
async fn idle(env: &Env) {
    tokio::time::timeout(IDLE_LIMIT, env.core.prefetch_idle()).await.expect("prefetch did not become idle");
}

fn lists(env: &Env) -> usize {
    env.drive.calls(Method::List)
}

/// The `list` calls that one first-page `enumerate(folder)` adds.
async fn lists_added_by_enumerate(env: &Env, folder: &FileId) -> usize {
    let before = lists(env);
    enumerate(env, folder).await;
    lists(env) - before
}

fn started(env: &Env, folder: &FileId) -> usize {
    env.drive.list_counts().started(folder)
}

/// The Given of S41: My Drive is listed and the lists of `A` and `B` are in memory.
async fn prefetched_tree(prefetch: PrefetchConfig) -> (Env, Tree) {
    let env = env_with(prefetch);
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    enumerate(&env, &env.my_drive()).await;
    idle(&env).await;
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (1, 1));
    (env, tree)
}

/// The Given of S42: the domain root is listed and the lists of My Drive and the empty `T` are in memory.
async fn prefetched_views() -> (Env, FileId) {
    let env = env_with(PrefetchConfig::default());
    let team = env.fake().add_team_folder("T");
    for name in ["x", "y", "z"] {
        env.drive.add_file(&env.my_drive(), name, name.as_bytes());
    }
    sync_and_sign_in(&env).await;
    enumerate(&env, &FileId::new(ROOT_CONTAINER)).await;
    idle(&env).await;
    (env, team)
}

fn names(page: &FpPage) -> BTreeSet<String> {
    page.items.iter().map(|i| i.name.clone()).collect()
}

fn fake_names(env: &Env, folder: &FileId) -> BTreeSet<String> {
    env.fake().children(folder).into_iter().map(|c| c.name).collect()
}

#[tokio::test]
async fn s41_listing_a_folder_lists_its_subfolders_ahead_in_memory_only() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    let root = env.my_drive();

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists(&env), 3);
    assert_eq!((started(&env, &root), started(&env, &tree.a), started(&env, &tree.b)), (1, 1, 1));
    assert_eq!(env.store().children(&tree.a).unwrap(), None);
    let working_set = env.core.enumerate_working_set(None).unwrap();
    assert_eq!(working_set.next_page, None);
    let children_of_a: Vec<String> = env.fake().children(&tree.a).iter().map(|c| c.file_id.to_string()).collect();
    assert!(ids(&working_set.items).iter().all(|id| !children_of_a.contains(id)));

    let page = enumerate(&env, &tree.a).await;

    let sizes: BTreeSet<(String, u64)> = page.items.iter().map(|i| (i.id.clone(), i.size)).collect();
    let expected: BTreeSet<(String, u64)> =
        env.fake().children(&tree.a).iter().map(|c| (c.file_id.to_string(), c.size)).collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(sizes, expected);
    assert_eq!(lists(&env), 3);
    assert_eq!(env.store().children(&tree.a).unwrap().map(|c| c.len()), Some(2));

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists(&env), 3);
}

#[tokio::test]
async fn s42_listing_the_domain_root_lists_the_views_ahead() {
    let (env, team) = prefetched_views().await;
    let root = env.my_drive();

    assert_eq!(lists(&env), 2);
    assert_eq!((started(&env, &root), started(&env, &team)), (1, 1));

    let page = enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(names(&page), BTreeSet::from(["x".to_owned(), "y".to_owned(), "z".to_owned()]));
    assert_eq!(lists(&env), 2);
}

#[tokio::test]
async fn s43_without_a_session_nothing_is_listed_ahead_and_nobody_logs_in() {
    let env = env_with(PrefetchConfig::default());
    env.sync().await;
    let domain_root = FileId::new(ROOT_CONTAINER);

    enumerate(&env, &domain_root).await;
    idle(&env).await;

    assert_eq!(env.login.logins(), 0);
    assert_eq!(lists(&env), 0);

    env.core.sign_in(None).await.unwrap();
    enumerate(&env, &domain_root).await;
    idle(&env).await;

    assert_eq!(started(&env, &env.my_drive()), 1, "the same call lists ahead once a session exists");
}

#[tokio::test]
async fn s44_a_prefetched_list_does_not_start_the_level_below_it() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    let a1 = folder_with_files(&env, &tree.a, "A1", 1);
    sync_and_sign_in(&env).await;

    enumerate(&env, &env.my_drive()).await;
    idle(&env).await;

    assert_eq!(lists(&env), 3);
    assert_eq!(started(&env, &a1), 0);

    enumerate(&env, &tree.a).await;
    idle(&env).await;

    assert_eq!(lists(&env), 4);
    assert_eq!(started(&env, &a1), 1);
}

#[tokio::test]
async fn s45_the_first_limit_folders_by_lowercase_name_are_listed_ahead() {
    let env = env_with(PrefetchConfig { limit: 2, ..PrefetchConfig::default() });
    let root = env.my_drive();
    let upper_c = folder_with_files(&env, &root, "C", 1);
    let b = folder_with_files(&env, &root, "b", 1);
    let a = folder_with_files(&env, &root, "a", 1);
    assert!(upper_c < b && b < a, "the file_id order is C, b, a");
    sync_and_sign_in(&env).await;

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists(&env), 3);
    assert_eq!(lists_added_by_enumerate(&env, &a).await, 0);
    assert_eq!(lists_added_by_enumerate(&env, &b).await, 0);

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(started(&env, &upper_c), 0, "a listed folder inside the limit does not give its place to the next");
    assert_eq!(lists_added_by_enumerate(&env, &upper_c).await, 1);
}

#[tokio::test]
async fn s45_folders_with_the_same_lowercase_name_are_ordered_by_file_id() {
    let env = env_with(PrefetchConfig { limit: 1, ..PrefetchConfig::default() });
    let root = env.my_drive();
    let lower = folder_with_files(&env, &root, "x", 1);
    let upper = folder_with_files(&env, &root, "X", 1);
    assert!(lower < upper, "x has the smaller file_id");
    sync_and_sign_in(&env).await;

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists_added_by_enumerate(&env, &lower).await, 0);
    assert_eq!(lists_added_by_enumerate(&env, &upper).await, 1);
}

#[tokio::test]
async fn s45_limit_zero_turns_prefetch_off() {
    let env = env_with(PrefetchConfig { limit: 0, ..PrefetchConfig::default() });
    standard_tree(&env);
    sync_and_sign_in(&env).await;

    enumerate(&env, &env.my_drive()).await;
    idle(&env).await;

    assert_eq!(lists(&env), 1);
}

#[tokio::test]
async fn s45_the_default_limit_is_32_folders() {
    let env = env_with(PrefetchConfig::default());
    let root = env.my_drive();
    let folders: Vec<FileId> = (0..33).map(|n| folder_with_files(&env, &root, &format!("d{n:02}"), 1)).collect();
    sync_and_sign_in(&env).await;

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists(&env), 33);
    let listed_ahead: Vec<usize> = folders.iter().map(|f| started(&env, f)).collect();
    let mut expected = vec![1; 32];
    expected.push(0);
    assert_eq!(listed_ahead, expected, "only the last folder in name order is left out");
}

#[tokio::test]
async fn s46_a_result_is_not_used_after_the_folder_change_id_changed() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    env.drive.add_file(&tree.a, "n.txt", b"new");
    env.core.poll_once().await.unwrap();
    let before = lists(&env);

    let page = enumerate(&env, &tree.a).await;

    assert_eq!(page.items.len(), 3);
    assert!(names(&page).contains("n.txt"));
    assert_eq!(lists(&env) - before, 1);
}

#[tokio::test]
async fn s46_a_view_root_result_is_not_used_after_its_change_id_changed() {
    let (env, team) = prefetched_views().await;
    assert_eq!(started(&env, &team), 1);
    env.drive.add_file(&team, "n.txt", b"new");
    env.core.poll_once().await.unwrap();
    let before = lists(&env);

    let page = enumerate(&env, &team).await;

    assert_eq!(names(&page), BTreeSet::from(["n.txt".to_owned()]));
    assert_eq!(lists(&env) - before, 1);
}

#[tokio::test]
async fn s46_a_folder_is_listed_ahead_again_after_its_change_id_changed() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    env.drive.add_file(&tree.a, "n.txt", b"new");
    env.core.poll_once().await.unwrap();

    enumerate(&env, &env.my_drive()).await;
    idle(&env).await;

    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (2, 1));
    let before = lists(&env);
    let page = enumerate(&env, &tree.a).await;
    assert_eq!(lists(&env), before);
    assert_eq!(page.items.len(), 3);
    assert!(names(&page).contains("n.txt"));
}

#[tokio::test(start_paused = true)]
async fn s47_a_result_exactly_as_old_as_the_ttl_is_used() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;

    tokio::time::advance(Duration::from_secs(300)).await;

    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 0);
}

#[tokio::test(start_paused = true)]
async fn s47_the_ttl_counts_from_the_end_of_the_list() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.a);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.a)).await;

    tokio::time::advance(Duration::from_secs(200)).await;
    env.drive.release_lists_of(&tree.a);
    idle(&env).await;
    tokio::time::advance(Duration::from_secs(200)).await;

    assert_eq!(env.drive.list_counts().completed(&tree.a), 1);
    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 0);
}

#[tokio::test(start_paused = true)]
async fn s47_a_result_older_than_the_ttl_is_not_used() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;

    tokio::time::advance(Duration::from_secs(301)).await;

    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 1);
}

#[tokio::test(start_paused = true)]
async fn s47_a_result_younger_than_the_ttl_is_used() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;

    tokio::time::advance(Duration::from_secs(299)).await;

    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 0);
}

#[tokio::test(start_paused = true)]
async fn s47_an_expired_result_is_listed_ahead_again() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    let before = lists(&env);

    tokio::time::advance(Duration::from_secs(301)).await;
    enumerate(&env, &env.my_drive()).await;
    idle(&env).await;

    assert_eq!(lists(&env) - before, 2);
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (2, 2));
}

#[tokio::test]
async fn s48_a_stale_result_is_corrected_by_the_next_poll() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    let original = fake_names(&env, &tree.a);
    let anchor = env.core.current_anchor().unwrap();
    let new = env.drive.add_file(&tree.a, "n.txt", b"new");
    let before = lists(&env);

    let page = enumerate(&env, &tree.a).await;

    assert_eq!(names(&page), original);
    assert_eq!(lists(&env), before);

    env.core.poll_once().await.unwrap();

    let changes = env.core.changes_since(&anchor).unwrap();
    assert!(changes.updated.iter().any(|i| i.id == new.as_str() && i.name == "n.txt"));
}

async fn a_failed_prefetch_leaves_the_foreground_and_the_session_alone(error: DriveError) {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.fail_lists_of(&tree.a, error);

    let listed = env.core.enumerate(env.my_drive().as_str(), None).await;
    idle(&env).await;

    assert_eq!(listed.map(|page| page.items.len()), Ok(3));
    assert_eq!(started(&env, &tree.a), 1, "the prefetch of A ran and failed");
    assert_eq!(env.login.logins(), 1);

    env.drive.stop_failing_lists_of(&tree.a);
    let before = lists(&env);
    let page = enumerate(&env, &tree.a).await;

    assert_eq!(names(&page), fake_names(&env, &tree.a));
    assert_eq!(page.items.len(), 2);
    assert_eq!(lists(&env) - before, 1);
    assert_eq!(lists_added_by_enumerate(&env, &tree.b).await, 0);
    assert_eq!(env.login.logins(), 1);
}

#[tokio::test]
async fn s49_an_expired_session_in_a_prefetch_does_not_reach_the_foreground() {
    a_failed_prefetch_leaves_the_foreground_and_the_session_alone(DriveError::SessionExpired).await;
}

#[tokio::test]
async fn s49_a_network_error_in_a_prefetch_does_not_reach_the_foreground() {
    a_failed_prefetch_leaves_the_foreground_and_the_session_alone(DriveError::Network("down".into())).await;
}

#[tokio::test]
async fn s50_creating_an_item_clears_the_results() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    let root = env.my_drive();

    env.core.create_item(root.as_str(), "x", true, None, 0, sink().as_ref(), &token()).await.unwrap();

    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 1);
}

#[tokio::test]
async fn s50_modifying_an_item_clears_the_results() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    let rename = FpModify { new_name: Some("y.txt".into()), ..FpModify::default() };

    env.core.modify_item(tree.file.as_str(), &rename, None, 0, sink().as_ref(), &token()).await.unwrap();

    assert_eq!(lists_added_by_enumerate(&env, &tree.a).await, 1);
}

#[tokio::test]
async fn s50_deleting_an_item_drops_the_result_of_a_running_prefetch() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.b);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.b)).await;

    env.core.delete_item(tree.file.as_str(), &token()).await.unwrap();
    env.drive.release_lists_of(&tree.b);
    idle(&env).await;

    assert_eq!(env.drive.list_counts().completed(&tree.b), 1, "the prefetch of B ran to its end");
    assert_eq!(lists_added_by_enumerate(&env, &tree.b).await, 1);
}

#[tokio::test]
async fn s50_a_prefetch_that_has_not_started_is_not_listed_after_a_local_change() {
    let env = env_with(PrefetchConfig { concurrency: 1, ..PrefetchConfig::default() });
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.a);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.a)).await;

    env.core.delete_item(tree.file.as_str(), &token()).await.unwrap();
    env.drive.release_lists_of(&tree.a);
    idle(&env).await;

    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (1, 0));
}

#[tokio::test]
async fn s51_shutdown_ends_the_running_prefetch_before_it_logs_out() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.a);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.a) && c.completed(&tree.b) == 1).await;

    env.core.shutdown().await;

    assert_eq!(env.login.logouts(), 1);
    assert_eq!(env.login.lists_running_at_logout(), [0]);

    env.drive.release_lists_of(&tree.a);
    idle(&env).await;

    assert_eq!(env.login.logins(), 1);
    assert_eq!(env.drive.list_counts().completed(&tree.a), 0);

    assert_eq!(lists_added_by_enumerate(&env, &tree.b).await, 1);
    assert_eq!(env.login.logins(), 2);
}

#[tokio::test]
async fn s51_shutdown_also_cancels_a_prefetch_that_has_not_started() {
    let env = env_with(PrefetchConfig { concurrency: 1, ..PrefetchConfig::default() });
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.a);
    env.drive.hold_lists_of(&tree.b);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.running >= 1).await;

    env.core.shutdown().await;
    env.drive.release_lists_of(&tree.a);
    env.drive.release_lists_of(&tree.b);
    idle(&env).await;

    let counts = env.drive.list_counts();
    assert_eq!(counts.started(&tree.a) + counts.started(&tree.b), 1);
    assert_eq!(counts.completed(&tree.a) + counts.completed(&tree.b), 0);
}

#[tokio::test]
async fn s52_the_foreground_does_not_wait_and_a_scheduled_folder_is_not_scheduled_twice() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    let root = env.my_drive();
    env.drive.hold_lists_of(&tree.a);
    env.drive.hold_lists_of(&tree.b);

    let first = tokio::time::timeout(FOREGROUND_LIMIT, env.core.enumerate(root.as_str(), None)).await;
    let second = tokio::time::timeout(FOREGROUND_LIMIT, env.core.enumerate(root.as_str(), None)).await;
    env.drive.release_lists_of(&tree.a);
    env.drive.release_lists_of(&tree.b);
    idle(&env).await;

    assert_eq!(first.expect("enumerate waited for the prefetch").map(|page| page.items.len()), Ok(3));
    assert_eq!(second.expect("enumerate waited for the prefetch").map(|page| page.items.len()), Ok(3));
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (1, 1));
}

#[tokio::test]
async fn s53_a_result_with_more_than_max_items_children_is_not_kept() {
    let env = env_with(PrefetchConfig { max_items: 2, ..PrefetchConfig::default() });
    let root = env.my_drive();
    let a = folder_with_files(&env, &root, "A", 3);
    let b = folder_with_files(&env, &root, "B", 2);
    sync_and_sign_in(&env).await;

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!(lists_added_by_enumerate(&env, &a).await, 1);
    assert_eq!(lists_added_by_enumerate(&env, &b).await, 0);
}

#[tokio::test]
async fn s53_the_oldest_result_leaves_when_max_entries_is_reached() {
    let env = env_with(PrefetchConfig { max_entries: 1, ..PrefetchConfig::default() });
    let root = env.my_drive();
    let team = env.fake().add_team_folder("T");
    let a = folder_with_files(&env, &root, "A", 1);
    let b = folder_with_files(&env, &team, "B", 1);
    sync_and_sign_in(&env).await;

    enumerate(&env, &root).await;
    idle(&env).await;
    enumerate(&env, &team).await;
    idle(&env).await;

    assert_eq!((started(&env, &a), started(&env, &b)), (1, 1));
    assert_eq!(lists_added_by_enumerate(&env, &a).await, 1);
    assert_eq!(lists_added_by_enumerate(&env, &b).await, 0);
}

#[tokio::test(start_paused = true)]
async fn s53_the_result_that_was_listed_first_is_the_one_that_leaves() {
    let env = env_with(PrefetchConfig { max_entries: 2, ..PrefetchConfig::default() });
    let views = [env.my_drive(), env.fake().add_team_folder("T1"), env.fake().add_team_folder("T2")];
    let first = folder_with_files(&env, &views[0], "A", 1);
    let second = folder_with_files(&env, &views[1], "B", 1);
    let third = folder_with_files(&env, &views[2], "C", 1);
    sync_and_sign_in(&env).await;

    for view in &views {
        enumerate(&env, view).await;
        idle(&env).await;
        tokio::time::advance(Duration::from_secs(1)).await;
    }

    assert_eq!(lists_added_by_enumerate(&env, &second).await, 0);
    assert_eq!(lists_added_by_enumerate(&env, &third).await, 0);
    assert_eq!(lists_added_by_enumerate(&env, &first).await, 1);
}

/// Rule 6: a result that is not usable is removed. With `max_entries = 2`, the stale result of `B`
/// would otherwise keep its place and push the older, still usable result of `A` out.
#[tokio::test(start_paused = true)]
async fn a_result_that_is_not_usable_leaves_memory_when_its_folder_is_scheduled_again() {
    let env = env_with(PrefetchConfig { max_entries: 2, ..PrefetchConfig::default() });
    let views = [env.my_drive(), env.fake().add_team_folder("T1"), env.fake().add_team_folder("T2")];
    let a = folder_with_files(&env, &views[0], "A", 1);
    let b = folder_with_files(&env, &views[1], "B", 1);
    folder_with_files(&env, &views[2], "C", 1);
    sync_and_sign_in(&env).await;
    for view in &views[..2] {
        enumerate(&env, view).await;
        idle(&env).await;
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    env.drive.add_file(&b, "n.txt", b"new");
    env.core.poll_once().await.unwrap();
    env.drive.fail_lists_of(&b, DriveError::Network("down".into()));

    enumerate(&env, &views[1]).await;
    idle(&env).await;
    enumerate(&env, &views[2]).await;
    idle(&env).await;

    assert_eq!(started(&env, &b), 2, "B was listed ahead again, and that list failed");
    assert_eq!(lists_added_by_enumerate(&env, &a).await, 0);
}

/// My Drive with 5 folders whose `list` waits; returns the largest number of `list` calls that ran
/// at one time after all of them were released.
async fn max_running_lists_for_five_folders(concurrency: usize) -> usize {
    let env = env_with(PrefetchConfig { concurrency, ..PrefetchConfig::default() });
    let root = env.my_drive();
    let folders: Vec<FileId> = (0..5).map(|n| folder_with_files(&env, &root, &format!("d{n}"), 1)).collect();
    sync_and_sign_in(&env).await;
    folders.iter().for_each(|f| env.drive.hold_lists_of(f));

    enumerate(&env, &root).await;
    env.drive.wait_for_lists(|c| c.running >= concurrency).await;
    folders.iter().for_each(|f| env.drive.release_lists_of(f));
    idle(&env).await;

    assert_eq!(lists(&env), 6);
    env.drive.list_counts().max_running
}

#[tokio::test]
async fn s54_two_prefetch_lists_run_at_one_time() {
    assert_eq!(max_running_lists_for_five_folders(2).await, 2);
}

#[tokio::test]
async fn s54_concurrency_one_runs_one_prefetch_list_at_a_time() {
    assert_eq!(max_running_lists_for_five_folders(1).await, 1);
}

#[tokio::test]
async fn s54_the_concurrency_limit_covers_every_trigger_of_the_core() {
    let env = env_with(PrefetchConfig::default());
    let root = env.my_drive();
    let team = env.fake().add_team_folder("T");
    let held = [
        folder_with_files(&env, &root, "A", 1),
        folder_with_files(&env, &root, "B", 1),
        folder_with_files(&env, &team, "C", 1),
        folder_with_files(&env, &team, "D", 1),
    ];
    sync_and_sign_in(&env).await;
    held.iter().for_each(|f| env.drive.hold_lists_of(f));

    enumerate(&env, &root).await;
    enumerate(&env, &team).await;
    env.drive.wait_for_lists(|c| c.running >= 2).await;
    held.iter().for_each(|f| env.drive.release_lists_of(f));
    idle(&env).await;

    assert_eq!(held.iter().map(|f| started(&env, f)).collect::<Vec<_>>(), [1, 1, 1, 1]);
    assert_eq!(env.drive.list_counts().max_running, 2);
}

#[tokio::test]
async fn s55_the_change_id_is_read_before_the_list_starts() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_lists_of(&tree.a);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.a)).await;
    env.drive.add_file(&tree.a, "n.txt", b"new");
    env.core.poll_once().await.unwrap();
    env.drive.release_lists_of(&tree.a);
    idle(&env).await;
    assert_eq!(env.drive.list_counts().completed(&tree.a), 1, "the prefetch of A returned its old children");
    let before = lists(&env);

    let page = enumerate(&env, &tree.a).await;

    assert_eq!(page.items.len(), 3);
    assert!(names(&page).contains("n.txt"));
    assert_eq!(lists(&env) - before, 1);
}

#[tokio::test]
async fn s56_a_result_is_not_used_when_the_folder_left_the_store() {
    let (env, tree) = prefetched_tree(PrefetchConfig::default()).await;
    env.fake().delete(&tree.a);
    env.core.poll_once().await.unwrap();
    assert!(env.store().item(&tree.a).unwrap().is_none());
    let before = lists(&env);

    let listed = env.core.enumerate(tree.a.as_str(), None).await;

    assert_eq!(listed, Err(CoreError::NotFound));
    assert_eq!(lists(&env) - before, 1);
}

#[tokio::test]
async fn s57_enumerate_does_not_wait_for_a_running_prefetch_of_the_same_folder() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    env.drive.hold_next_list_of(&tree.a);
    enumerate(&env, &env.my_drive()).await;
    env.drive.wait_for_lists(|c| c.is_running(&tree.a)).await;

    let listed = tokio::time::timeout(FOREGROUND_LIMIT, env.core.enumerate(tree.a.as_str(), None)).await;

    let page = listed.expect("enumerate waited for the prefetch").unwrap();
    assert_eq!(names(&page), fake_names(&env, &tree.a));
    assert_eq!(page.items.len(), 2);
    assert_eq!(started(&env, &tree.a), 2);

    env.drive.release_lists_of(&tree.a);
    idle(&env).await;
}

#[tokio::test]
async fn s58_a_later_page_does_not_start_a_prefetch() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    let root = env.my_drive();
    env.list_into_store(&root);

    env.core.enumerate(root.as_str(), Some(&2u64.to_be_bytes())).await.unwrap();
    idle(&env).await;

    assert_eq!(lists(&env), 0);

    enumerate(&env, &root).await;
    idle(&env).await;

    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (1, 1), "the first page of the same folder does");
}

#[tokio::test]
async fn s58_a_folder_outside_the_store_does_not_start_a_prefetch() {
    let env = env_with(PrefetchConfig::default());
    let parent = env.fake().create_folder(&env.my_drive(), "parent");
    let folder = folder_with_files(&env, &parent, "F", 3);
    let below = folder_with_files(&env, &folder, "G", 1);
    sync_and_sign_in(&env).await;

    let page = enumerate(&env, &folder).await;
    idle(&env).await;

    assert_eq!(page.items.len(), 4);
    assert_eq!(env.store().children(&folder).unwrap(), None);
    assert_eq!(started(&env, &below), 0);
}

#[tokio::test]
async fn s58_a_poll_does_not_start_a_prefetch() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    sync_and_sign_in(&env).await;
    let root = env.my_drive();
    env.list_into_store(&root);
    env.drive.add_file(&root, "remote.txt", b"remote");

    let summary = env.core.poll_once().await.unwrap();
    idle(&env).await;

    assert!(summary.journal_added >= 1);
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (0, 0));
}

/// Polls `future` on this thread with no tokio runtime, as Swift polls a uniffi future.
fn block_on_without_tokio<F: Future>(future: F) -> F::Output {
    struct Unpark(std::thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// `#[uniffi::export(async_runtime = "tokio")]` wraps each `SynCore` future in `Compat::new`
/// (uniffi_macros 0.32.2, `export/scaffolding.rs`), and Swift polls it outside any tokio runtime.
/// These two tests run `Core` the same way, so the background tasks are on async-compat's own
/// runtime thread and not on the caller's.
#[test]
fn prefetch_runs_when_the_call_is_polled_as_uniffi_polls_it() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);

    let from_memory = block_on_without_tokio(Compat::new(async {
        sync_and_sign_in(&env).await;
        enumerate(&env, &env.my_drive()).await;
        idle(&env).await;
        lists_added_by_enumerate(&env, &tree.a).await == 0
    }));

    assert!(tokio::runtime::Handle::try_current().is_err(), "the test thread has no tokio runtime");
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (1, 1));
    assert!(from_memory);
}

#[test]
fn shutdown_ends_a_prefetch_that_runs_on_the_uniffi_runtime_thread() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);

    block_on_without_tokio(Compat::new(async {
        sync_and_sign_in(&env).await;
        env.drive.hold_lists_of(&tree.a);
        enumerate(&env, &env.my_drive()).await;
        env.drive.wait_for_lists(|c| c.is_running(&tree.a)).await;
        env.core.shutdown().await;
    }));

    assert_eq!(env.login.lists_running_at_logout(), [0]);
    assert_eq!(env.drive.list_counts().completed(&tree.a), 0);
}

/// A runtime that has shut down drops a new task inside `spawn` (tokio 1.54 `OwnedTasks::bind`),
/// on the calling thread. The call must still answer and leave nothing scheduled; a `Prefetcher`
/// that spawned while it held its lock would stop here for ever.
#[test]
fn a_prefetch_spawned_on_a_runtime_that_has_shut_down_is_dropped_at_once() {
    let env = env_with(PrefetchConfig::default());
    let tree = standard_tree(&env);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let closed = runtime.handle().clone();
    drop(runtime);
    let _context = closed.enter();

    let page = block_on_without_tokio(async {
        sync_and_sign_in(&env).await;
        let page = enumerate(&env, &env.my_drive()).await;
        env.core.prefetch_idle().await;
        page
    });

    assert_eq!(page.items.len(), 3);
    assert_eq!((started(&env, &tree.a), started(&env, &tree.b)), (0, 0));
}
