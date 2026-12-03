//! Work done in a second process ("Concurrent process writes all succeed", "Visible field
//! change changes the metadata version", "Two processes create the database together").
//! The parent re-runs this test binary with
//! `--ignored --exact child::child_process_entry` and `CHILD_ROLE` set. Without `CHILD_ROLE`
//! (for example in a plain `-- --ignored` run) the entry point returns at once.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use drive_model::FileId;
use sync_core::{LocalMutation, StoreConfig, SyncStore};

use crate::support::{CHILD_ROLE, decode_items};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn wait_for(path: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !PathBuf::from(path).exists() {
        assert!(Instant::now() < deadline, "parent never signalled");
        std::thread::yield_now();
    }
}

#[test]
#[ignore = "entry point for child processes"]
fn child_process_entry() {
    let Ok(role) = std::env::var(CHILD_ROLE) else { return };
    let db = PathBuf::from(var("SYNC_CORE_DB"));
    match role.as_str() {
        "open" => {
            wait_for(&var("SYNC_CORE_GO"));
            let store = SyncStore::open(&db, StoreConfig::default()).unwrap();
            let report = format!("{} {}", store.schema_version().unwrap(), store.current_anchor().unwrap().store_id);
            std::fs::write(var("SYNC_CORE_OUT"), report).unwrap();
        }
        "metadata" => {
            let store = SyncStore::open(&db, StoreConfig::default()).unwrap();
            let (_, version) = store.item(&FileId::new(var("SYNC_CORE_ITEM"))).unwrap().expect("item");
            std::fs::write(var("SYNC_CORE_OUT"), version.metadata.to_string()).unwrap();
        }
        "mutate" => {
            let store = SyncStore::open(&db, StoreConfig::default()).unwrap();
            let items = decode_items(&std::fs::read_to_string(var("SYNC_CORE_ITEMS")).unwrap());
            wait_for(&var("SYNC_CORE_GO"));
            for item in items {
                store.apply_local_mutation(LocalMutation::Upserted(item)).unwrap();
            }
        }
        other => panic!("unknown child role {other}"),
    }
}
