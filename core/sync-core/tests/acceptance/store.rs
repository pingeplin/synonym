use std::num::NonZeroU32;

use drive_model::{FileId, UploadJournal, UploadKey};
use sync_core::{Anchor, ROOT_CONTAINER, StoreConfig, SyncError, SyncStore};

use crate::support::{Env, ids, sorted, spawn_child, wait_ok};

fn open(path: &std::path::Path) -> SyncStore {
    SyncStore::open(path, StoreConfig::default()).unwrap()
}

#[test]
fn s1_a_new_database_is_empty_and_in_wal_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");

    let store = open(&path);

    assert_eq!(store.schema_version().unwrap(), 1);
    let mode: String =
        rusqlite::Connection::open(&path).unwrap().query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal");
    let anchor = store.current_anchor().unwrap();
    assert_eq!(anchor.seq, 0);
    let changes = store.changes_since(anchor).unwrap();
    assert!(changes.updated.is_empty() && changes.deleted.is_empty());
    assert_eq!(changes.next, anchor);
    assert_eq!(store.children(&FileId::new(ROOT_CONTAINER)).unwrap(), Some(vec![]));
}

#[test]
fn s1_two_new_databases_have_different_store_ids() {
    let dir = tempfile::tempdir().unwrap();

    let a = open(&dir.path().join("a.db")).current_anchor().unwrap();
    let b = open(&dir.path().join("b.db")).current_anchor().unwrap();

    assert_ne!(a.store_id, b.store_id);
}

#[test]
fn s16_anchor_encoding_round_trips_and_is_big_endian() {
    for s in [0, 1, 2, 0x0102_0304_0506_0708, u64::MAX] {
        for v in [0, 1, 0x1122_3344_5566_7788, u64::MAX] {
            let bytes = Anchor { store_id: s, seq: v }.to_bytes();
            assert_eq!(bytes.len(), 16);
            assert_eq!(&bytes[..8], &s.to_be_bytes());
            assert_eq!(&bytes[8..], &v.to_be_bytes());
            assert_eq!(Anchor::from_bytes(&bytes).unwrap(), Anchor { store_id: s, seq: v });
        }
    }
    assert_eq!(Anchor { store_id: 2, seq: 1 }.to_bytes(), [0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 1]);
    for len in [0, 1, 8, 15, 17, 32] {
        assert_eq!(Anchor::from_bytes(&vec![0u8; len]), Err(SyncError::InvalidAnchor), "length {len}");
    }
}

#[tokio::test]
async fn s21_journal_keeps_the_newest_rows_and_expires_older_anchors() {
    let env =
        Env::with_config(StoreConfig { journal_retention: NonZeroU32::new(100).unwrap(), ..StoreConfig::default() });
    let root = env.root();
    env.sync(&[&root]).await;
    let start = env.anchor();
    let mut created = Vec::new();
    for i in 0..150 {
        created.push(env.fake.create_file(&root, &format!("n{i:03}"), "x"));
        assert_eq!(env.poll().await.journal_added, 1);
    }
    let at = |seq: u64| Anchor { store_id: start.store_id, seq: start.seq + seq };
    assert_eq!(env.anchor(), at(150));

    assert_eq!(env.store.changes_since(at(0)), Err(SyncError::AnchorExpired));
    assert_eq!(env.store.changes_since(at(49)), Err(SyncError::AnchorExpired));
    assert_eq!(ids(&env.changes(at(50)).updated), sorted(created[50..].to_vec()));
    assert_eq!(ids(&env.changes(at(140)).updated), sorted(created[140..].to_vec()));
}

#[tokio::test]
async fn s21_short_journal_is_returned_from_seq_zero() {
    let env =
        Env::with_config(StoreConfig { journal_retention: NonZeroU32::new(100).unwrap(), ..StoreConfig::default() });
    let root = env.root();
    env.poll().await;
    env.enumerate(&root);
    for i in 0..4 {
        env.fake.create_file(&root, &format!("n{i}"), "x");
    }
    env.poll().await;
    assert_eq!(env.anchor().seq, 5, "1 view root + 4 files");

    let all = env.store.changes_since(Anchor { store_id: env.anchor().store_id, seq: 0 }).unwrap();

    assert_eq!(all.updated.len(), 5);
}

#[test]
fn s27_newer_schema_is_refused_without_touching_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.db");
    drop(open(&path));
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute("UPDATE meta SET value = '99' WHERE key = 'schema_version'", []).unwrap();
    }
    let before = std::fs::read(&path).unwrap();

    let result = SyncStore::open(&path, StoreConfig::default());

    assert!(matches!(result, Err(SyncError::SchemaTooNew { found: 99, supported: 1 })), "{:?}", result.err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn s28_random_bytes_are_reported_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for (i, len) in [16usize, 512, 4096, 65536].into_iter().enumerate() {
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let path = dir.path().join(format!("garbage{i}.db"));
        std::fs::write(&path, &bytes).unwrap();

        let result = SyncStore::open(&path, StoreConfig::default());

        assert!(matches!(result, Err(SyncError::Corrupt(_) | SyncError::Db(_))), "len {len}: {:?}", result.err());
    }
}

#[tokio::test]
async fn s29_anchors_from_the_future_or_another_store_are_rejected() {
    let env = Env::new();
    let root = env.root();
    env.poll().await;
    env.enumerate(&root);
    for i in 0..4 {
        env.fake.create_file(&root, &format!("n{i}"), "x");
    }
    env.poll().await;
    let current = env.anchor();
    assert_eq!(current.seq, 5);

    let ahead = Anchor { store_id: current.store_id, seq: 6 };
    assert_eq!(env.store.changes_since(ahead), Err(SyncError::InvalidAnchor));

    let other = open(&env.dir.path().join("other.db")).current_anchor().unwrap();
    let foreign = Anchor { store_id: other.store_id, seq: 1 };
    assert_eq!(env.store.changes_since(foreign), Err(SyncError::AnchorExpired));
}

#[tokio::test]
async fn s29_anchor_from_a_deleted_database_is_expired_after_the_new_journal_passes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sync.db");
    let fake = sync_core::testing::FakeDrive::new();
    let root = fake.my_drive();
    let old_anchor = {
        let poller = sync_core::Poller::new(open(&path), fake.clone());
        let store = open(&path);
        poller.poll_once().await.unwrap();
        store.record_enumeration(&root, &fake.children(&root)).unwrap();
        for i in 0..4 {
            fake.create_file(&root, &format!("old{i}"), "x");
        }
        poller.poll_once().await.unwrap();
        store.current_anchor().unwrap()
    };
    assert_eq!(old_anchor.seq, 5);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }

    let poller = sync_core::Poller::new(open(&path), fake.clone());
    let store = open(&path);
    poller.poll_once().await.unwrap();
    store.record_enumeration(&root, &fake.children(&root)).unwrap();
    for i in 0..9 {
        fake.create_file(&root, &format!("new{i}"), "x");
    }
    poller.poll_once().await.unwrap();
    assert!(store.current_anchor().unwrap().seq >= 10);

    assert_eq!(store.changes_since(old_anchor), Err(SyncError::AnchorExpired));
}

#[test]
fn s35_concurrent_creation_yields_one_schema_and_one_store_id() {
    let dir = tempfile::tempdir().unwrap();
    for round in 0..20 {
        let path = dir.path().join(format!("race{round}.db"));
        let go = dir.path().join(format!("go{round}"));
        let out = dir.path().join(format!("child{round}.txt"));
        let child = spawn_child(
            "open",
            &[
                ("SYNC_CORE_DB", path.display().to_string()),
                ("SYNC_CORE_GO", go.display().to_string()),
                ("SYNC_CORE_OUT", out.display().to_string()),
            ],
        );
        std::fs::write(&go, b"go").unwrap();

        let store = open(&path);

        wait_ok(child);
        let child_report = std::fs::read_to_string(&out).unwrap();
        let (version, store_id) = child_report.trim().split_once(' ').unwrap();
        assert_eq!(store.schema_version().unwrap(), 1);
        assert_eq!(version, "1");
        assert_eq!(store_id.parse::<u64>().unwrap(), store.current_anchor().unwrap().store_id, "round {round}");
    }
}

#[test]
fn s36_upload_journal_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("u.db");
    let k = UploadKey { parent: FileId::new("p"), name: "a.bin".into(), size: 10, modified_time: 1000 };
    let k2 = UploadKey { name: "b.bin".into(), ..k.clone() };
    {
        let store = open(&path);
        store.save(&k, "t1").unwrap();
        store.save(&k2, "other").unwrap();
    }

    let store = open(&path);

    assert_eq!(store.load(&k).unwrap().as_deref(), Some("t1"));
    store.save(&k, "t2").unwrap();
    assert_eq!(store.load(&k).unwrap().as_deref(), Some("t2"));
    store.remove(&k).unwrap();
    assert_eq!(store.load(&k).unwrap(), None);
    assert_eq!(store.load(&k2).unwrap().as_deref(), Some("other"));
}

#[test]
fn s36_size_and_modified_time_are_part_of_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("u.db"));
    let k = UploadKey { parent: FileId::new("p"), name: "a.bin".into(), size: 10, modified_time: 1000 };
    store.save(&k, "t1").unwrap();

    assert_eq!(store.load(&UploadKey { size: 11, ..k.clone() }).unwrap(), None);
    assert_eq!(store.load(&UploadKey { modified_time: 1001, ..k.clone() }).unwrap(), None);
    assert_eq!(store.load(&UploadKey { parent: FileId::new("q"), ..k.clone() }).unwrap(), None);
    assert_eq!(store.load(&k).unwrap().as_deref(), Some("t1"));
}

#[tokio::test]
async fn is_enumerated_agrees_with_children_for_every_kind_of_folder() {
    let env = Env::new();
    let listed = env.fake.create_folder(&env.root(), "listed");
    let unlisted = env.fake.create_folder(&env.root(), "unlisted");
    env.fake.create_file(&listed, "a.txt", "a");
    env.sync(&[&env.root(), &listed]).await;
    let folders = [FileId::new(ROOT_CONTAINER), env.root(), listed, unlisted, FileId::new("not-in-the-store")];

    let enumerated: Vec<bool> = folders.iter().map(|f| env.store.is_enumerated(f).unwrap()).collect();

    assert_eq!(enumerated, [true, true, true, false, false]);
    let has_children: Vec<bool> = folders.iter().map(|f| env.store.children(f).unwrap().is_some()).collect();
    assert_eq!(enumerated, has_children);
}
