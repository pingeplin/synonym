//! The Swift ↔ Rust interface of Synonym (spec 2611.0006): one `SynCore` per process ties
//! `syno-connect`, `syno-drive` and `sync-core` together.

mod backend;
mod cancel;
mod core;
mod error;
mod mapping;
mod permission;
mod prefetch;
mod session;
mod transport;
mod types;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sync_core::StoreConfig;
use syno_drive::DriveClient;

pub use cancel::{CancelToken, ProgressSink};
pub use error::CoreError;
pub use mapping::root_item;
pub use transport::{ConnectorTransport, SessionLogin};
pub use types::{
    ConnectTarget, ConnectionRoute, CoreConfig, Fetched, FpCapabilities, FpChanges, FpItem, FpModify, FpPage,
    PollSummary, RelayChoice, RelayTarget, Secrets, SignInResult, StorageQuota,
};

use crate::core::{Core, CoreParts};
use crate::prefetch::PrefetchConfig;

uniffi::setup_scaffolding!();

#[derive(uniffi::Object)]
pub struct SynCore {
    core: Core<DriveClient>,
    transport: Arc<ConnectorTransport>,
}

#[uniffi::export(async_runtime = "tokio")]
impl SynCore {
    /// Opens the store only; the first call that needs the NAS connects and logs in.
    #[uniffi::constructor]
    pub fn new(config: CoreConfig, secrets: Option<Secrets>) -> Result<Arc<Self>, CoreError> {
        let target = config.target.to_target()?;
        let relay_file = config.relay_file.map(PathBuf::from);
        let transport = Arc::new(ConnectorTransport::new(target, config.relay_policy.into(), relay_file));
        let core = Core::new(CoreParts {
            store_path: config.store_path.into(),
            store_config: StoreConfig::default(),
            page_size: config.page_size,
            credentials: secrets.map(|s| s.credentials(&config.account)),
            login: Arc::new(SessionLogin { transport: transport.clone() }),
            connection: transport.clone(),
            prefetch: PrefetchConfig::default(),
        })?;
        Ok(Arc::new(SynCore { core, transport }))
    }

    pub async fn item(&self, id: String) -> Result<FpItem, CoreError> {
        self.core.item(&id).await
    }

    pub async fn enumerate(&self, folder: String, page: Option<Vec<u8>>) -> Result<FpPage, CoreError> {
        self.core.enumerate(&folder, page.as_deref()).await
    }

    /// Every item in the store.
    pub fn enumerate_working_set(&self, page: Option<Vec<u8>>) -> Result<FpPage, CoreError> {
        self.core.enumerate_working_set(page.as_deref())
    }

    pub fn current_anchor(&self) -> Result<Vec<u8>, CoreError> {
        self.core.current_anchor()
    }

    pub fn changes_since(&self, anchor: Vec<u8>) -> Result<FpChanges, CoreError> {
        self.core.changes_since(&anchor)
    }

    pub async fn fetch_contents(
        &self,
        id: String,
        dest_dir: String,
        progress: Arc<dyn ProgressSink>,
        cancel: Arc<CancelToken>,
    ) -> Result<Fetched, CoreError> {
        let (item, path) = self.core.fetch_contents(&id, Path::new(&dest_dir), progress.as_ref(), &cancel).await?;
        Ok(Fetched { item, path: path.to_string_lossy().into_owned() })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_item(
        &self,
        parent: String,
        name: String,
        is_folder: bool,
        content_path: Option<String>,
        modified_time: i64,
        progress: Arc<dyn ProgressSink>,
        cancel: Arc<CancelToken>,
    ) -> Result<FpItem, CoreError> {
        let content = content_path.as_deref().map(Path::new);
        self.core.create_item(&parent, &name, is_folder, content, modified_time, progress.as_ref(), &cancel).await
    }

    pub async fn modify_item(
        &self,
        id: String,
        changes: FpModify,
        content_path: Option<String>,
        modified_time: i64,
        progress: Arc<dyn ProgressSink>,
        cancel: Arc<CancelToken>,
    ) -> Result<FpItem, CoreError> {
        let content = content_path.as_deref().map(Path::new);
        self.core.modify_item(&id, &changes, content, modified_time, progress.as_ref(), &cancel).await
    }

    pub async fn delete_item(&self, id: String, cancel: Arc<CancelToken>) -> Result<(), CoreError> {
        self.core.delete_item(&id, &cancel).await
    }

    pub async fn sign_in(&self, otp: Option<String>) -> Result<SignInResult, CoreError> {
        self.core.sign_in(otp).await
    }

    pub async fn poll_once(&self) -> Result<PollSummary, CoreError> {
        self.core.poll_once().await
    }

    /// The number of discrepancies when a reconcile ran; `None` when none was due.
    pub async fn reconcile_if_due(&self) -> Result<Option<u32>, CoreError> {
        self.core.reconcile_if_due().await
    }

    /// The quota of the account's home; `None` when the NAS does not report one.
    pub async fn storage_quota(&self) -> Result<Option<StorageQuota>, CoreError> {
        self.core.storage_quota().await
    }

    pub fn set_relay_policy(&self, choice: RelayChoice) {
        self.core.set_relay_policy(choice);
    }

    pub fn network_changed(&self) {
        self.core.network_changed();
    }

    /// Logs out, waiting at most 2 seconds.
    pub async fn shutdown(&self) {
        self.core.shutdown().await;
    }

    /// The HostApp's relay allow-list: every address this core may connect to. For a
    /// QuickConnect target that was never resolved, it waits at most 10 seconds for Serv.php.
    pub async fn relay_targets(&self) -> Vec<RelayTarget> {
        self.transport.relay_targets().await.into_iter().map(|(host, port)| RelayTarget { host, port }).collect()
    }

    /// Whether this core's connections currently go through the HostApp's relay.
    pub fn uses_relay(&self) -> bool {
        self.transport.uses_relay()
    }
}
