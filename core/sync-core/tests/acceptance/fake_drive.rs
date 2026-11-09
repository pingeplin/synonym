//! `FakeDrive` must reproduce the live probe, not the implementation's needs.

use std::collections::BTreeSet;

use drive_model::{DriveError, DriveRead, FileId};
use sync_core::testing::{Call, FakeDrive};

struct Probe {
    fake: FakeDrive,
    paths: Vec<(&'static str, FileId)>,
}

impl Probe {
    fn change_ids(&self) -> Vec<(&'static str, Option<u64>)> {
        self.paths.iter().map(|(name, id)| (*name, self.fake.item(id).map(|i| i.change_id))).collect()
    }

    /// Runs `op`, then checks which recorded paths changed and which did not.
    fn step(&mut self, op: impl FnOnce(&mut Self), changed: &[&str], unchanged: &[&str]) {
        let before = self.change_ids();
        op(self);
        let after = self.change_ids();
        let moved: BTreeSet<&str> =
            before.iter().zip(&after).filter(|(b, a)| b.1.is_some() && b.1 != a.1).map(|(b, _)| b.0).collect();
        for name in changed {
            assert!(moved.contains(name), "{name} should change");
        }
        for name in unchanged {
            assert!(!moved.contains(name), "{name} should stay");
        }
    }
}

/// live-probe §1 table, step by step; "—" cells are not checked.
#[test]
fn change_id_propagation_matches_live_probe_section_1() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let probe_dir = fake.create_folder(&root, "hm-probe-test");
    let a = fake.create_folder(&probe_dir, "a");
    let b = fake.create_folder(&a, "b");
    let f = fake.create_file(&b, "f.txt", "1");
    let mut p = Probe {
        fake,
        paths: vec![("/mydrive", root), ("hm-probe-test", probe_dir.clone()), ("a", a), ("a/b", b.clone())],
    };

    p.step(|p| p.fake.modify(&f, "2"), &["/mydrive", "hm-probe-test", "a", "a/b"], &[]);
    let mut c = FileId::new("");
    p.step(|p| c = p.fake.create_folder(&probe_dir, "c"), &[], &["a"]);
    p.paths.push(("c", c.clone()));
    p.step(|p| p.fake.delete(&f), &["/mydrive", "hm-probe-test", "a", "a/b"], &["c"]);
    let mut g = FileId::new("");
    p.step(|p| g = p.fake.create_file(&c, "g.txt", "g"), &["/mydrive", "hm-probe-test", "c"], &["a"]);
    p.step(|p| p.fake.rename(&g, "h.txt"), &["/mydrive", "hm-probe-test", "c"], &["a"]);
    p.step(|p| p.fake.move_to(&g, &b), &["/mydrive", "hm-probe-test", "a", "a/b", "c"], &[]);
}

#[test]
fn counter_step_varies_so_tests_cannot_rely_on_it() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let mut steps = BTreeSet::new();
    let mut last = fake.item(&root).unwrap().change_id;
    for i in 0..6 {
        fake.create_file(&root, &format!("f{i}"), "x");
        let now = fake.item(&root).unwrap().change_id;
        steps.insert(now - last);
        last = now;
    }
    assert!(steps.len() > 1, "steps {steps:?}");
}

#[test]
fn views_have_separate_counters() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let team = fake.add_team_folder("T");
    let before = fake.item(&root).unwrap().change_id;

    fake.create_file(&team, "x", "x");

    assert_eq!(fake.item(&root).unwrap().change_id, before);
}

#[tokio::test]
async fn deleted_items_leave_list_and_get() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let d = fake.create_folder(&root, "d");
    let inner = fake.create_file(&d, "inner", "x");

    fake.delete(&d);

    assert!(fake.list(&root).await.unwrap().iter().all(|i| i.file_id != d));
    assert_eq!(fake.get(&inner).await, Err(DriveError::NotFound));
}

#[tokio::test]
async fn ids_survive_rename_modify_and_move() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let x = fake.create_folder(&root, "x");
    let f = fake.create_file(&root, "f", "1");

    fake.rename(&f, "g");
    fake.modify(&f, "2");
    fake.move_to(&f, &x);
    fake.move_to(&x, &root);

    let listed = fake.list(&x).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file_id, f);
    assert_eq!(listed[0].name, "g");
}

#[tokio::test]
async fn rename_keeps_the_hash_and_new_content_changes_it() {
    let fake = FakeDrive::new();
    let f = fake.create_file(&fake.my_drive(), "f", "1");
    let original = fake.get(&f).await.unwrap().hash;

    fake.rename(&f, "g");
    assert_eq!(fake.get(&f).await.unwrap().hash, original);
    fake.modify(&f, "2");
    assert_ne!(fake.get(&f).await.unwrap().hash, original);
}

#[tokio::test]
async fn view_root_looks_like_files_get_mydrive() {
    let fake = FakeDrive::new();

    let root = fake.get(&fake.my_drive()).await.unwrap();

    assert_eq!(root.parent_id, FileId::new("0"));
    assert_eq!(root.name, "");
}

#[tokio::test]
async fn silent_edit_changes_content_but_no_change_id() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let f = fake.create_file(&root, "f", "1");
    let before = (fake.item(&root).unwrap(), fake.item(&f).unwrap());

    fake.silent_edit(&f, "2");

    assert_eq!(fake.item(&root).unwrap().change_id, before.0.change_id);
    let after = fake.item(&f).unwrap();
    assert_eq!(after.change_id, before.1.change_id);
    assert_ne!(after.hash, before.1.hash);
}

#[tokio::test]
async fn calls_are_recorded_and_failures_injected() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    fake.fail_call(2);
    fake.fail_next_list(&root);

    assert!(fake.list_views().await.is_ok());
    assert!(matches!(fake.get(&root).await, Err(DriveError::Network(_))));
    assert!(matches!(fake.list(&root).await, Err(DriveError::Network(_))));
    assert!(fake.list(&root).await.is_ok());
    assert_eq!(
        fake.calls(),
        vec![Call::ListViews, Call::Get(root.clone()), Call::List(root.clone()), Call::List(root.clone())]
    );
}

#[tokio::test]
async fn after_list_hook_runs_after_the_listing_is_taken() {
    let fake = FakeDrive::new();
    let root = fake.my_drive();
    let hook_root = root.clone();
    fake.on_after_list(&root, move |f: &FakeDrive| {
        f.create_file(&hook_root, "late", "x");
    });

    let first = fake.list(&root).await.unwrap();

    assert!(first.is_empty());
    assert_eq!(fake.children(&root).len(), 1);
}
