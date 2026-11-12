//! All File Provider decisions, generic over the Drive API so tests run without a NAS.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use drive_model::{
    DriveError, DriveRead, DriveWrite, FileId, Item, ItemKind, TaskError, TaskOutcome, UploadRequest, View,
};
use secrecy::ExposeSecret;
use sync_core::{Anchor, LocalMutation, Poller, ROOT_CONTAINER, StoreConfig, SyncError, SyncStore};
use syno_drive::Credentials;

use crate::backend::{ConnectionState, Login};
use crate::cancel::{CancelToken, ProgressSink, Transfer};
use crate::error::{Failure, from_sync};
use crate::mapping::{fp_item, fp_item_versioned, is_view_root, page, page_offset};
use crate::prefetch::{PrefetchConfig, Prefetcher, Sessions};
use crate::{ConnectionRoute, CoreError, FpChanges, FpItem, FpModify, FpPage, PollSummary, RelayChoice, SignInResult};

const FILES_API: &str = "SYNO.SynologyDrive.Files";
const LOGOUT_LIMIT: Duration = Duration::from_secs(2);

/// The current `DriveClient`, shared with the `Poller`.
struct ClientSlot<D>(RwLock<Option<Arc<D>>>);

impl<D> ClientSlot<D> {
    fn get(&self) -> Option<Arc<D>> {
        self.0.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn replace(&self, client: Option<Arc<D>>) -> Option<Arc<D>> {
        std::mem::replace(&mut *self.0.write().unwrap_or_else(|p| p.into_inner()), client)
    }
}

impl<D: Send + Sync> Sessions<D> for ClientSlot<D> {
    fn current(&self) -> Option<Arc<D>> {
        self.get()
    }
}

/// Lets the `Poller`, which owns its `DriveRead`, use whatever client `Core` holds now.
struct CurrentClient<D>(Arc<ClientSlot<D>>);

impl<D> CurrentClient<D> {
    /// No client means the session was dropped; `Core` answers that with its one re-login.
    fn client(&self) -> Result<Arc<D>, DriveError> {
        self.0.get().ok_or(DriveError::SessionExpired)
    }
}

#[async_trait]
impl<D: DriveRead + 'static> DriveRead for CurrentClient<D> {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.client()?.list_views().await
    }

    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.client()?.list(folder).await
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.client()?.get(id).await
    }
}

pub(crate) struct CoreParts<D> {
    pub store_path: PathBuf,
    pub store_config: StoreConfig,
    pub page_size: u32,
    pub credentials: Option<Credentials>,
    pub login: Arc<dyn Login<D>>,
    pub connection: Arc<dyn ConnectionState>,
    pub prefetch: PrefetchConfig,
}

pub(crate) struct Core<D> {
    store: SyncStore,
    poller: Poller<CurrentClient<D>>,
    slot: Arc<ClientSlot<D>>,
    prefetcher: Prefetcher<D>,
    credentials: Mutex<Option<Credentials>>,
    login_lock: tokio::sync::Mutex<()>,
    login: Arc<dyn Login<D>>,
    connection: Arc<dyn ConnectionState>,
    page_size: usize,
}

fn store_error(e: SyncError) -> CoreError {
    from_sync(&e, None)
}

fn api_error(errors: &[TaskError]) -> CoreError {
    CoreError::Api { code: errors.first().map_or(0, |e| e.code), api: FILES_API.into() }
}

fn unique_path(dir: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    dir.join(format!("synonym-{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

impl<D: DriveWrite + 'static> Core<D> {
    /// Opens the store twice (one connection for the `Poller`); never connects or logs in.
    pub(crate) fn new(parts: CoreParts<D>) -> Result<Self, CoreError> {
        if let Some(dir) = parts.store_path.parent() {
            std::fs::create_dir_all(dir).map_err(CoreError::internal)?;
        }
        let store = SyncStore::open(&parts.store_path, parts.store_config.clone()).map_err(store_error)?;
        let slot = Arc::new(ClientSlot(RwLock::new(None)));
        let poller_store = SyncStore::open(&parts.store_path, parts.store_config).map_err(store_error)?;
        Ok(Core {
            store,
            poller: Poller::new(poller_store, CurrentClient(slot.clone())),
            prefetcher: Prefetcher::new(parts.prefetch, slot.clone()),
            slot,
            credentials: Mutex::new(parts.credentials),
            login_lock: tokio::sync::Mutex::new(()),
            login: parts.login,
            connection: parts.connection,
            page_size: parts.page_size.max(1) as usize,
        })
    }

    pub(crate) async fn item(&self, id: &str) -> Result<FpItem, CoreError> {
        if id == ROOT_CONTAINER {
            return Ok(crate::root_item());
        }
        let id = &FileId::new(id);
        if let Some((item, version)) = self.store.item(id).map_err(store_error)? {
            return Ok(fp_item_versioned(&item, version));
        }
        let item = self.with_client(|c| async move { Ok(c.get(id).await?) }).await?;
        Ok(fp_item(&item))
    }

    pub(crate) async fn enumerate(&self, folder: &str, page_token: Option<&[u8]>) -> Result<FpPage, CoreError> {
        let offset = page_offset(page_token)?;
        let first_page = page_token.is_none();
        let folder = FileId::new(folder);
        if let Some(children) = self.store.children(&folder).map_err(store_error)? {
            self.prefetch_below(&children, first_page);
            return Ok(page(&children, offset, self.page_size));
        }
        let folder_ref = &folder;
        let mut listed = match self.prefetched(&folder)? {
            Some(listed) => listed,
            None => self.with_client(|c| async move { Ok(c.list(folder_ref).await?) }).await?,
        };
        match self.store.record_enumeration(&folder, &listed) {
            Ok(()) => {
                let children = self.store.children(&folder).map_err(store_error)?.unwrap_or_default();
                self.prefetch_below(&children, first_page);
                Ok(page(&children, offset, self.page_size))
            }
            Err(SyncError::UnknownFolder(_)) => {
                listed.sort_by(|a, b| a.file_id.cmp(&b.file_id));
                Ok(page(&listed, offset, usize::MAX))
            }
            Err(e) => Err(store_error(e)),
        }
    }

    /// What a background `list` of `folder` kept, when the store still has the `change_id` it had then.
    fn prefetched(&self, folder: &FileId) -> Result<Option<Vec<Item>>, CoreError> {
        let stored = self.store.item(folder).map_err(store_error)?;
        Ok(self.prefetcher.take(folder, stored.map(|(item, _)| item.change_id)))
    }

    /// Only the first page of a folder the store has listed starts the next level.
    fn prefetch_below(&self, children: &[Item], first_page: bool) {
        if first_page {
            // A folder the store cannot answer for counts as listed: prefetch must not fail the caller.
            self.prefetcher.schedule(children, |folder| self.store.is_enumerated(folder).unwrap_or(true));
        }
    }

    /// Every stored item, found by walking the enumerated folders from the domain root.
    pub(crate) fn enumerate_working_set(&self, page_token: Option<&[u8]>) -> Result<FpPage, CoreError> {
        let offset = page_offset(page_token)?;
        let mut items = Vec::new();
        let mut folders = VecDeque::from([FileId::new(ROOT_CONTAINER)]);
        while let Some(folder) = folders.pop_front() {
            for child in self.store.children(&folder).map_err(store_error)?.unwrap_or_default() {
                if child.kind == ItemKind::Folder {
                    folders.push_back(child.file_id.clone());
                }
                items.push(child);
            }
        }
        Ok(page(&items, offset, self.page_size))
    }

    pub(crate) fn current_anchor(&self) -> Result<Vec<u8>, CoreError> {
        Ok(self.store.current_anchor().map_err(store_error)?.to_bytes().to_vec())
    }

    pub(crate) fn changes_since(&self, anchor: &[u8]) -> Result<FpChanges, CoreError> {
        let anchor = Anchor::from_bytes(anchor).map_err(store_error)?;
        let changes = self.store.changes_since(anchor).map_err(store_error)?;
        Ok(FpChanges {
            updated: changes.updated.iter().map(fp_item).collect(),
            deleted: changes.deleted.iter().map(FileId::to_string).collect(),
            next_anchor: changes.next.to_bytes().to_vec(),
        })
    }

    pub(crate) async fn fetch_contents(
        &self,
        id: &str,
        dest_dir: &Path,
        progress: &dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<(FpItem, PathBuf), CoreError> {
        let id = FileId::new(id);
        if self.is_stored_folder(&id)? {
            return Err(CoreError::NotAFile);
        }
        let dest = unique_path(dest_dir);
        let transfer = Transfer { sink: progress, cancel };
        let result = cancel.run(self.download(&id, &dest, &transfer)).await;
        let result = result.and_then(|item| {
            self.store.apply_local_mutation(LocalMutation::Upserted(item.clone())).map_err(store_error)?;
            Ok(item)
        });
        match result {
            Ok(item) => Ok((fp_item(&item), dest)),
            Err(e) => {
                let _ = std::fs::remove_file(&dest);
                Err(e)
            }
        }
    }

    async fn download(&self, id: &FileId, dest: &Path, transfer: &Transfer<'_>) -> Result<Item, CoreError> {
        let item = self.with_client(|c| async move { Ok(c.get(id).await?) }).await?;
        if item.kind == ItemKind::Folder {
            return Err(CoreError::NotAFile);
        }
        self.with_client(|c| async move { Ok(c.download(id, dest, transfer).await?) }).await?;
        Ok(item)
    }

    /// The domain root, a view root, or a folder the store knows; none of them has contents.
    fn is_stored_folder(&self, id: &FileId) -> Result<bool, CoreError> {
        if id.as_str() == ROOT_CONTAINER {
            return Ok(true);
        }
        let stored = self.store.item(id).map_err(store_error)?;
        Ok(stored.is_some_and(|(item, _)| item.kind == ItemKind::Folder || is_view_root(&item)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_item(
        &self,
        parent: &str,
        name: &str,
        is_folder: bool,
        content_path: Option<&Path>,
        modified_time: i64,
        progress: &dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<FpItem, CoreError> {
        if parent == ROOT_CONTAINER {
            return Err(CoreError::NotPermitted);
        }
        let parent = FileId::new(parent);
        let transfer = Transfer { sink: progress, cancel };
        let created = cancel
            .run(async {
                if is_folder {
                    let parent = &parent;
                    self.with_client(|c| async move { Ok(c.create_folder(parent, name).await?) }).await
                } else {
                    let local_path = content_path.ok_or_else(|| CoreError::internal("a new file needs content"))?;
                    let request = UploadRequest {
                        local_path: local_path.to_owned(),
                        parent: parent.clone(),
                        name: name.to_owned(),
                        modified_time,
                    };
                    self.upload(&request, &transfer).await
                }
            })
            .await?;
        self.prefetcher.clear();
        self.store.apply_local_mutation(LocalMutation::Upserted(created.clone())).map_err(store_error)?;
        if is_folder && self.store.item(&created.file_id).map_err(store_error)?.is_some() {
            self.store.record_enumeration(&created.file_id, &[]).map_err(store_error)?;
        }
        Ok(fp_item(&created))
    }

    async fn upload(&self, request: &UploadRequest, transfer: &Transfer<'_>) -> Result<Item, CoreError> {
        let journal = &self.store;
        self.with_client(|c| async move { Ok(c.upload(request.clone(), journal, transfer).await?) }).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn modify_item(
        &self,
        id: &str,
        changes: &FpModify,
        content_path: Option<&Path>,
        modified_time: i64,
        progress: &dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<FpItem, CoreError> {
        let id = FileId::new(id);
        self.refuse_roots(&id)?;
        if changes.new_parent.as_deref() == Some(ROOT_CONTAINER) {
            return Err(CoreError::NotPermitted);
        }
        if *changes == FpModify::default() {
            return self.item(id.as_str()).await;
        }
        let transfer = Transfer { sink: progress, cancel };
        let id_ref = &id;
        let item = cancel
            .run(async {
                if let Some(new_parent) = &changes.new_parent {
                    let new_parent = &FileId::new(new_parent);
                    let outcome = self.with_client(|c| async move { Ok(c.move_to(id_ref, new_parent).await?) }).await?;
                    if let TaskOutcome::Failed { errors } = outcome {
                        return Err(api_error(&errors));
                    }
                }
                if let Some(new_name) = &changes.new_name {
                    self.with_client(|c| async move { Ok(c.rename(id_ref, new_name).await?) }).await?;
                }
                if changes.content {
                    let local_path = content_path.ok_or_else(|| CoreError::internal("new content has no file"))?;
                    let current = self.with_client(|c| async move { Ok(c.get(id_ref).await?) }).await?;
                    let request = UploadRequest {
                        local_path: local_path.to_owned(),
                        parent: current.parent_id,
                        name: current.name,
                        modified_time,
                    };
                    self.upload(&request, &transfer).await?;
                }
                self.with_client(|c| async move { Ok(c.get(id_ref).await?) }).await
            })
            .await?;
        self.prefetcher.clear();
        self.store.apply_local_mutation(LocalMutation::Upserted(item.clone())).map_err(store_error)?;
        Ok(fp_item(&item))
    }

    /// Moves to the NAS recycle bin. An item that is already gone counts as deleted.
    pub(crate) async fn delete_item(&self, id: &str, cancel: &CancelToken) -> Result<(), CoreError> {
        let id = FileId::new(id);
        self.refuse_roots(&id)?;
        let id_ref = &id;
        let outcome = cancel
            .run(self.with_client(|c| async move {
                match c.delete(id_ref).await {
                    Ok(outcome) => Ok(Some(outcome)),
                    Err(DriveError::NotFound) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }))
            .await?;
        if let Some(TaskOutcome::Failed { errors }) = outcome {
            return Err(api_error(&errors));
        }
        self.prefetcher.clear();
        self.store.apply_local_mutation(LocalMutation::Deleted(id)).map_err(store_error)
    }

    /// The domain root holds only the views, and a view root cannot be renamed, moved or deleted.
    fn refuse_roots(&self, id: &FileId) -> Result<(), CoreError> {
        if id.as_str() == ROOT_CONTAINER {
            return Err(CoreError::NotPermitted);
        }
        match self.store.item(id).map_err(store_error)? {
            Some((item, _)) if is_view_root(&item) => Err(CoreError::NotPermitted),
            _ => Ok(()),
        }
    }

    pub(crate) async fn sign_in(&self, otp: Option<String>) -> Result<SignInResult, CoreError> {
        let credentials = self.credentials()?;
        let _guard = self.login_lock.lock().await;
        self.slot.replace(None);
        let (client, device) = self.login.login(&credentials, otp).await.map_err(|e| self.core_error(e.into()))?;
        self.slot.replace(Some(Arc::new(client)));
        if let Some(device) = &device
            && let Some(stored) = self.credentials.lock().unwrap_or_else(|p| p.into_inner()).as_mut()
        {
            stored.device = Some(device.clone());
        }
        Ok(SignInResult {
            device_name: device.as_ref().map(|d| d.device_name.clone()),
            did: device.as_ref().map(|d| d.did.expose_secret().to_owned()),
        })
    }

    pub(crate) async fn poll_once(&self) -> Result<PollSummary, CoreError> {
        let poller = &self.poller;
        self.connection.clear_route();
        let report = self.with_client(|_| async move { Ok(poller.poll_once().await?) }).await?;
        Ok(PollSummary {
            journal_added: report.journal_added,
            requests: report.requests,
            failed_views: report.failed_views.len() as u32,
            route: self.connection.route().map(ConnectionRoute::from),
        })
    }

    /// `None` when the reconcile interval has not passed; otherwise the number of discrepancies.
    pub(crate) async fn reconcile_if_due(&self) -> Result<Option<u32>, CoreError> {
        let now = SystemTime::now();
        if !self.store.reconcile_due(now).map_err(store_error)? {
            return Ok(None);
        }
        let poller = &self.poller;
        let report = self.with_client(|_| async move { Ok(poller.reconcile(now).await?) }).await?;
        Ok(Some(report.discrepancies.len() as u32))
    }

    pub(crate) fn set_relay_policy(&self, choice: RelayChoice) {
        self.connection.set_relay_policy(choice.into());
    }

    pub(crate) fn network_changed(&self) {
        self.connection.network_changed();
    }

    /// Ends the background lists, then logs out the session; both together wait at most 2 seconds.
    /// A list that still ran after the logout would make `syno-drive` log in again.
    pub(crate) async fn shutdown(&self) {
        let session = self.slot.replace(None);
        let stop = async {
            self.prefetcher.stop().await;
            if let Some(client) = session {
                self.login.logout(client).await;
            }
        };
        if tokio::time::timeout(LOGOUT_LIMIT, stop).await.is_err() {
            tracing::info!("shutdown did not finish within 2 seconds; the session expires on the NAS");
        }
    }

    /// Returns when no background list is scheduled or running.
    #[cfg(test)]
    pub(crate) async fn prefetch_idle(&self) {
        self.prefetcher.idle().await;
    }

    fn credentials(&self) -> Result<Credentials, CoreError> {
        self.credentials.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or(CoreError::NotAuthenticated)
    }

    fn core_error(&self, failure: Failure) -> CoreError {
        failure.into_core(self.connection.last_error().as_ref())
    }

    async fn client(&self) -> Result<Arc<D>, CoreError> {
        if let Some(client) = self.slot.get() {
            return Ok(client);
        }
        let _guard = self.login_lock.lock().await;
        if let Some(client) = self.slot.get() {
            return Ok(client);
        }
        self.connect().await
    }

    /// Replaces `stale` with a new session, unless another call already did.
    async fn relogin(&self, stale: &Arc<D>) -> Result<Arc<D>, CoreError> {
        let _guard = self.login_lock.lock().await;
        if let Some(client) = self.slot.get().filter(|c| !Arc::ptr_eq(c, stale)) {
            return Ok(client);
        }
        self.slot.replace(None);
        self.connect().await
    }

    async fn connect(&self) -> Result<Arc<D>, CoreError> {
        let credentials = self.credentials()?;
        let (client, _) = self.login.login(&credentials, None).await.map_err(|e| self.core_error(e.into()))?;
        let client = Arc::new(client);
        self.slot.replace(Some(client.clone()));
        Ok(client)
    }

    /// Runs `op` with the session, logging in first when there is none. `syno-drive` already
    /// re-logs in once inside a session; a `SessionExpired` here means that failed too, so the whole
    /// session is replaced once and `op` runs once more.
    async fn with_client<'a, T, F, Fut>(&'a self, op: F) -> Result<T, CoreError>
    where
        F: Fn(Arc<D>) -> Fut,
        Fut: Future<Output = Result<T, Failure>> + 'a,
    {
        let client = self.client().await?;
        match op(client.clone()).await {
            Err(f) if f.is_session_expired() => {
                let fresh = self.relogin(&client).await?;
                match op(fresh).await {
                    Err(f) if f.is_session_expired() => Err(CoreError::NotAuthenticated),
                    result => result.map_err(|f| self.core_error(f)),
                }
            }
            result => result.map_err(|f| self.core_error(f)),
        }
    }
}
