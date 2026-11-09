use std::collections::HashSet;

use drive_model::FileId;
use sync_core::LocalMutation;

use crate::support::{Env, encode_items, spawn_child, wait_ok};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().build().unwrap()
}

#[test]
fn s23_two_threads_and_a_child_process_write_one_database() {
    let env = Env::new();
    let root = env.root();
    let l = env.fake.create_folder(&root, "L");
    let p = env.fake.create_folder(&root, "P");
    let l_files: Vec<FileId> = (0..400).map(|i| env.fake.create_file(&l, &format!("l{i:03}"), "old")).collect();
    runtime().block_on(env.sync(&[&root, &l, &p]));
    let start = env.anchor();
    for id in &l_files {
        env.fake.modify(id, "new");
    }
    let uploaded: Vec<_> = l_files.iter().map(|id| env.fake.item(id).unwrap()).collect();
    let items_file = env.dir.path().join("items.txt");
    std::fs::write(&items_file, encode_items(&uploaded[200..])).unwrap();
    let go = env.dir.path().join("go");
    let child_c = spawn_child(
        "mutate",
        &[
            ("SYNC_CORE_DB", env.path().display().to_string()),
            ("SYNC_CORE_ITEMS", items_file.display().to_string()),
            ("SYNC_CORE_GO", go.display().to_string()),
        ],
    );
    let Env { dir, fake, poller, store } = env;

    let (store, poller, p_files) = std::thread::scope(|s| {
        let thread_a = s.spawn(|| {
            for item in &uploaded[..200] {
                store.apply_local_mutation(LocalMutation::Upserted(item.clone())).unwrap();
            }
            store
        });
        let thread_b = s.spawn(|| {
            let rt = runtime();
            let mut created = Vec::new();
            for i in 0..200 {
                created.push(fake.create_file(&p, &format!("p{i:03}"), "x"));
                rt.block_on(poller.poll_once()).unwrap();
            }
            (poller, created)
        });
        std::fs::write(&go, b"go").unwrap();
        let store = thread_a.join().unwrap();
        let (poller, created) = thread_b.join().unwrap();
        (store, poller, created)
    });
    wait_ok(child_c);
    let env = Env { dir, fake, poller, store };
    runtime().block_on(env.poll());

    for item in &uploaded {
        assert_eq!(env.stored_hash(&item.file_id), item.hash);
    }
    let changes = env.changes(start);
    let updated: HashSet<&FileId> = changes.updated.iter().map(|i| &i.file_id).collect();
    assert!(p_files.iter().all(|id| updated.contains(id)), "a file created in P was not sent");
    assert!(changes.updated.iter().all(|i| i.parent_id == p || i.parent_id == l), "unexpected item sent");
    runtime().block_on(env.assert_caught_up());
}
