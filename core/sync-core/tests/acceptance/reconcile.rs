use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sync_core::testing::FakeDrive;
use sync_core::{Discrepancy, DiscrepancyKind, LocalMutation, StoreConfig, SyncError, SyncStore};
use tracing::Level;

use crate::support::{Env, LogCapture, find};

fn t0() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

const HOUR: Duration = Duration::from_secs(3600);

#[tokio::test(flavor = "current_thread")]
async fn s14_reconcile_finds_a_change_polling_missed() {
    let logs = LogCapture::start();
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root]).await;
    let before = env.anchor();

    env.fake.silent_edit(&f, "silently changed");
    assert_eq!(env.poll().await.journal_added, 0);
    let report = env.poller.reconcile(t0()).await.unwrap();

    assert_eq!(
        report.discrepancies,
        vec![Discrepancy { folder: root, file_id: f.clone(), kind: DiscrepancyKind::Changed }]
    );
    assert_eq!(find(&env.changes(before).updated, &f).unwrap().hash, env.fake.item(&f).unwrap().hash);
    assert_eq!(logs.count(Level::WARN, "sync_core::reconcile"), 1);
}

#[tokio::test]
async fn reconcile_reports_missing_and_unexpected_items() {
    let env = Env::new();
    let root = env.root();
    let gone = env.fake.create_file(&root, "gone", "x");
    env.sync(&[&root]).await;
    let stale = env.fake.children(&root);
    let fresh = env.fake.create_file(&root, "fresh", "x");
    env.fake.delete(&gone);
    env.store.record_enumeration(&root, &stale).unwrap();
    let mut expected = vec![
        Discrepancy { folder: root.clone(), file_id: fresh, kind: DiscrepancyKind::Missing },
        Discrepancy { folder: root.clone(), file_id: gone, kind: DiscrepancyKind::Unexpected },
    ];

    let mut found = env.poller.reconcile(t0()).await.unwrap().discrepancies;

    found.sort_by(|a, b| a.file_id.cmp(&b.file_id));
    expected.sort_by(|a, b| a.file_id.cmp(&b.file_id));
    assert_eq!(found, expected);
}

#[tokio::test]
async fn s15_reconcile_is_due_after_the_interval() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    assert!(env.store.reconcile_due(t0()).unwrap(), "never reconciled");

    env.poller.reconcile(t0()).await.unwrap();

    assert!(!env.store.reconcile_due(t0() + 6 * HOUR - Duration::from_secs(60)).unwrap());
    assert!(env.store.reconcile_due(t0() + 6 * HOUR).unwrap());
    assert!(env.store.reconcile_due(t0() - HOUR).unwrap(), "clock moved back");
}

#[tokio::test]
async fn s15_interval_comes_from_the_config() {
    let env = Env::with_config(StoreConfig { reconcile_interval: Duration::from_secs(600), ..StoreConfig::default() });
    let root = env.root();
    env.sync(&[&root]).await;

    env.poller.reconcile(t0()).await.unwrap();

    assert!(!env.store.reconcile_due(t0() + Duration::from_secs(599)).unwrap());
    assert!(env.store.reconcile_due(t0() + Duration::from_secs(600)).unwrap());
}

#[tokio::test]
async fn s15_failed_reconcile_does_not_count() {
    let env = Env::new();
    let root = env.root();
    env.sync(&[&root]).await;
    env.poller.reconcile(t0()).await.unwrap();
    env.fake.fail_call(env.fake.calls().len() + 1);

    let result = env.poller.reconcile(t0() + 7 * HOUR).await;

    assert!(matches!(result, Err(SyncError::Drive(_))), "{result:?}");
    assert!(env.store.reconcile_due(t0() + 7 * HOUR).unwrap());
}

#[tokio::test]
async fn reconcile_skips_a_folder_whose_listing_stays_inconsistent() {
    let env = Env::new();
    let root = env.root();
    let folder = env.fake.create_folder(&root, "F");
    env.sync(&[&root, &folder]).await;
    let counter = Arc::new(AtomicUsize::new(0));
    let hook_folder = folder.clone();
    let n = counter.clone();
    env.fake.on_after_list(&folder, move |fake: &FakeDrive| {
        let i = n.fetch_add(1, Ordering::SeqCst);
        fake.create_file(&hook_folder, &format!("busy{i}"), "x");
    });
    let lists_before = env.fake.list_calls(&folder);

    let report = env.poller.reconcile(t0()).await.unwrap();

    assert_eq!(env.fake.list_calls(&folder) - lists_before, 2);
    assert!(report.discrepancies.iter().all(|d| d.folder != folder), "{:?}", report.discrepancies);
    assert_eq!(env.store.children(&folder).unwrap(), Some(vec![]));
}

#[tokio::test]
async fn reconcile_skipped_by_the_optimistic_check_does_not_count() {
    let env = Env::new();
    let root = env.root();
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root]).await;
    env.poller.reconcile(t0()).await.unwrap();
    let extension = SyncStore::open(&env.path(), StoreConfig::default()).unwrap();
    let local = env.fake.item(&f).unwrap();
    env.poller.before_next_write(move || {
        extension.apply_local_mutation(LocalMutation::Upserted(local)).unwrap();
    });

    env.poller.reconcile(t0() + 7 * HOUR).await.unwrap();

    assert!(env.store.reconcile_due(t0() + 7 * HOUR).unwrap());
}

#[tokio::test]
async fn reconcile_failure_in_one_view_still_writes_the_others() {
    let env = Env::new();
    let root = env.root();
    let team = env.fake.add_team_folder("T");
    let f = env.fake.create_file(&root, "f", "x");
    env.sync(&[&root, &team]).await;
    let before = env.anchor();
    env.fake.silent_edit(&f, "changed");
    env.fake.fail_next_list(&team);

    let result = env.poller.reconcile(t0()).await;

    assert!(matches!(result, Err(SyncError::Drive(_))), "{result:?}");
    assert!(find(&env.changes(before).updated, &f).is_some());
    assert!(env.store.reconcile_due(t0()).unwrap());
}
