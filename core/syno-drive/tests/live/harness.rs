//! Live harness: one fresh `/mydrive/hm-test-<16 hex>/` per test, writes guarded to stay inside it,
//! cleanup (delete + check) and logout even when the test panics.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};

use drive_model::{
    DriveError, DriveRead, DriveWrite, FileId, Item, Progress, TaskOutcome, UploadJournal, UploadKey, UploadRequest,
    ViewKind,
};
use secrecy::SecretString;
use syno_drive::{Credentials, DriveClient, DriveConfig, Session, SystemClock, Transport};

use crate::support::{LiveEnv, PinnedTransport, WriteGuard, test_folder_name};

#[derive(Default)]
pub struct MemJournal {
    entries: Mutex<HashMap<UploadKey, String>>,
}

impl MemJournal {
    #[cfg_attr(not(feature = "live-slow"), allow(dead_code))]
    pub fn tmp_id(&self) -> Option<String> {
        self.entries.lock().unwrap().values().next().cloned()
    }
}

impl UploadJournal for MemJournal {
    fn load(&self, key: &UploadKey) -> Result<Option<String>, DriveError> {
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &UploadKey, tmp_id: &str) -> Result<(), DriveError> {
        self.entries.lock().unwrap().insert(key.clone(), tmp_id.to_owned());
        Ok(())
    }
    fn remove(&self, key: &UploadKey) -> Result<(), DriveError> {
        self.entries.lock().unwrap().remove(key);
        Ok(())
    }
}

pub struct Silent;

impl Progress for Silent {
    fn update(&self, _: u64, _: u64) {}
    fn is_cancelled(&self) -> bool {
        false
    }
}

pub fn credentials(env: &LiveEnv) -> Credentials {
    Credentials { account: env.account.clone(), password: SecretString::from(env.password.clone()), device: None }
}

pub async fn connect(env: &LiveEnv, transport: Arc<dyn Transport>, cfg: DriveConfig) -> DriveClient {
    let (session, device) = Session::connect(transport, credentials(env), None).await.expect("login");
    assert!(device.is_none());
    DriveClient::new(session, cfg, Arc::new(SystemClock))
}

/// The test's own folder. Every write goes through these methods, which refuse targets outside it.
pub struct Sandbox {
    pub client: DriveClient,
    pub root: FileId,
    pub folder: FileId,
    pub folder_name: String,
    inside: Mutex<HashSet<FileId>>,
    pub dir: tempfile::TempDir,
}

impl Sandbox {
    fn assert_inside(&self, id: &FileId) {
        assert!(self.inside.lock().unwrap().contains(id), "refusing to write outside the test folder: {id}");
    }

    fn adopt(&self, id: &FileId) {
        self.inside.lock().unwrap().insert(id.clone());
    }

    /// The same limits for raw-layer sessions: this folder and the items created inside it.
    pub fn write_guard(&self) -> WriteGuard {
        let ids = self.inside.lock().unwrap().iter().map(|id| id.to_string()).collect::<Vec<_>>();
        WriteGuard::new(format!("/mydrive/{}", self.folder_name), ids)
    }

    pub fn local_file(&self, name: &str, content: &[u8]) -> std::path::PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    pub fn request(&self, parent: &FileId, name: &str, content: &[u8], modified_time: i64) -> UploadRequest {
        self.assert_inside(parent);
        UploadRequest {
            local_path: self.local_file(name, content),
            parent: parent.clone(),
            name: name.into(),
            modified_time,
        }
    }

    pub async fn upload(
        &self,
        req: UploadRequest,
        journal: &MemJournal,
        progress: &dyn Progress,
    ) -> Result<Item, DriveError> {
        self.assert_inside(&req.parent);
        let item = self.client.upload(req, journal, progress, None).await?;
        self.adopt(&item.file_id);
        Ok(item)
    }

    pub async fn upload_bytes(&self, parent: &FileId, name: &str, content: &[u8], modified_time: i64) -> Item {
        let req = self.request(parent, name, content, modified_time);
        self.upload(req, &MemJournal::default(), &Silent).await.expect("upload")
    }

    pub async fn create_folder(&self, parent: &FileId, name: &str) -> Item {
        self.assert_inside(parent);
        let item = self.client.create_folder(parent, name, None).await.expect("create_folder");
        self.adopt(&item.file_id);
        item
    }

    pub async fn rename(&self, id: &FileId, name: &str) -> Item {
        self.assert_inside(id);
        self.client.rename(id, name, None).await.expect("rename")
    }

    pub async fn move_to(&self, id: &FileId, parent: &FileId) -> TaskOutcome {
        self.assert_inside(id);
        self.assert_inside(parent);
        let outcome = self.client.move_to(id, parent).await.expect("move_to");
        if let TaskOutcome::Succeeded { targets } = &outcome {
            targets.iter().for_each(|t| self.adopt(&t.file_id));
        }
        outcome
    }

    pub async fn delete(&self, id: &FileId) -> TaskOutcome {
        self.assert_inside(id);
        assert_ne!(id, &self.root);
        self.client.delete(id).await.expect("delete")
    }

    pub async fn download_bytes(&self, id: &FileId) -> Vec<u8> {
        let dest = self.dir.path().join(format!("download-{id}"));
        self.client.download(id, &dest, &Silent).await.expect("download");
        std::fs::read(Path::new(&dest)).unwrap()
    }
}

pub async fn my_drive_root(client: &DriveClient) -> FileId {
    let views = client.list_views().await.expect("list_views");
    views.into_iter().find(|v| v.kind == ViewKind::MyDrive).expect("My Drive view").root
}

/// Creates the sandbox, runs `body`, then deletes the folder, confirms it is gone and logs out.
pub async fn with_sandbox<F, Fut>(cfg: DriveConfig, body: F)
where
    F: FnOnce(Arc<Sandbox>) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let env = LiveEnv::from_env();
    let transport = Arc::new(PinnedTransport::new(&env));
    let client = connect(&env, transport, cfg).await;
    let root = my_drive_root(&client).await;
    let folder_name = test_folder_name();
    let folder = client.create_folder(&root, &folder_name, None).await.expect("create test folder");
    let sandbox = Arc::new(Sandbox {
        client,
        root: root.clone(),
        folder: folder.file_id.clone(),
        folder_name: folder_name.clone(),
        inside: Mutex::new(HashSet::from([folder.file_id.clone()])),
        dir: tempfile::tempdir().unwrap(),
    });
    let outcome = tokio::spawn(body(sandbox.clone())).await;

    let deleted = sandbox.client.delete(&sandbox.folder).await;
    let listed = sandbox.client.list(&root).await;
    let sandbox = Arc::try_unwrap(sandbox).ok().expect("sandbox still shared after the test");
    let logout = sandbox.client.logout().await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic.into_panic());
    }
    assert!(logout.is_ok(), "logout failed: {logout:?}");
    assert!(deleted.is_ok(), "cleanup delete failed: {deleted:?}");
    let listed = listed.expect("list My Drive after cleanup");
    assert!(!listed.iter().any(|i| i.name == folder_name), "the test folder is still in My Drive after cleanup");
}
