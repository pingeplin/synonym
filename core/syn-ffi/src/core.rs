//! All File Provider decisions, generic over the Drive API so tests run without a NAS.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use drive_model::{
    DriveError, DriveQuota, DriveWrite, ExpiryDoubt, FileId, Item, ItemKind, TaskOutcome, UploadRequest,
};
use sync_core::{Anchor, LocalMutation, Poller, ROOT_CONTAINER, StoreConfig, SyncError, SyncStore};
use syno_drive::Credentials;

use crate::backend::{ConnectionState, Login};
use crate::cancel::{CancelToken, ProgressSink, Transfer};
use crate::error::{from_store, from_task_errors};
use crate::mapping::{fp_item, fp_item_versioned, is_view_root, page, page_offset};
use crate::permission::{Needs, Question, may_be_permission};
use crate::prefetch::{PrefetchConfig, Prefetcher};
use crate::session::{CurrentClient, SessionKeeper};
use crate::{
    ConnectionRoute, CoreError, FpChanges, FpItem, FpModify, FpPage, PollSummary, RelayChoice, SignInResult,
    StorageQuota,
};

const LOGOUT_LIMIT: Duration = Duration::from_secs(2);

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
    prefetcher: Prefetcher<D>,
    session: SessionKeeper<D>,
    connection: Arc<dyn ConnectionState>,
    page_size: usize,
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
        let store = SyncStore::open(&parts.store_path, parts.store_config.clone()).map_err(from_store)?;
        let poller_store = SyncStore::open(&parts.store_path, parts.store_config).map_err(from_store)?;
        let session = SessionKeeper::new(parts.credentials, parts.login, parts.connection.clone());
        Ok(Core {
            store,
            poller: Poller::new(poller_store, session.current_client()),
            prefetcher: Prefetcher::new(parts.prefetch, session.sessions()),
            session,
            connection: parts.connection,
            page_size: parts.page_size.max(1) as usize,
        })
    }

    pub(crate) async fn item(&self, id: &str) -> Result<FpItem, CoreError> {
        if id == ROOT_CONTAINER {
            return Ok(crate::root_item());
        }
        let id = &FileId::new(id);
        if let Some((item, version)) = self.store.item(id).map_err(from_store)? {
            return Ok(fp_item_versioned(&item, version));
        }
        let item = self.session.with_client(|c| async move { Ok(c.get(id).await?) }).await?;
        Ok(fp_item(&item))
    }

    pub(crate) async fn enumerate(&self, folder: &str, page_token: Option<&[u8]>) -> Result<FpPage, CoreError> {
        let offset = page_offset(page_token)?;
        let first_page = page_token.is_none();
        let folder = FileId::new(folder);
        if let Some(children) = self.store.children(&folder).map_err(from_store)? {
            self.prefetch_below(&children, first_page);
            return Ok(page(&children, offset, self.page_size));
        }
        let folder_ref = &folder;
        let mut listed = match self.prefetched(&folder)? {
            Some(listed) => listed,
            None => self.session.with_client(|c| async move { Ok(c.list(folder_ref).await?) }).await?,
        };
        match self.store.record_enumeration(&folder, &listed) {
            Ok(()) => {
                let children = self.store.children(&folder).map_err(from_store)?.unwrap_or_default();
                self.prefetch_below(&children, first_page);
                Ok(page(&children, offset, self.page_size))
            }
            Err(SyncError::UnknownFolder(_)) => {
                listed.sort_by(|a, b| a.file_id.cmp(&b.file_id));
                Ok(page(&listed, offset, usize::MAX))
            }
            Err(e) => Err(from_store(e)),
        }
    }

    /// What a background `list` of `folder` kept, when the store still has the `change_id` it had then.
    fn prefetched(&self, folder: &FileId) -> Result<Option<Vec<Item>>, CoreError> {
        let stored = self.store.item(folder).map_err(from_store)?;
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
            for child in self.store.children(&folder).map_err(from_store)?.unwrap_or_default() {
                if child.kind == ItemKind::Folder {
                    folders.push_back(child.file_id.clone());
                }
                items.push(child);
            }
        }
        Ok(page(&items, offset, self.page_size))
    }

    pub(crate) fn current_anchor(&self) -> Result<Vec<u8>, CoreError> {
        Ok(self.store.current_anchor().map_err(from_store)?.to_bytes().to_vec())
    }

    pub(crate) fn changes_since(&self, anchor: &[u8]) -> Result<FpChanges, CoreError> {
        let anchor = Anchor::from_bytes(anchor).map_err(from_store)?;
        let changes = self.store.changes_since(anchor).map_err(from_store)?;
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
            self.store.apply_local_mutation(LocalMutation::Upserted(item.clone())).map_err(from_store)?;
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
        let item = self.session.with_client(|c| async move { Ok(c.get(id).await?) }).await?;
        if item.kind == ItemKind::Folder {
            return Err(CoreError::NotAFile);
        }
        self.session.with_client(|c| async move { Ok(c.download(id, dest, transfer).await?) }).await?;
        Ok(item)
    }

    /// The domain root, a view root, or a folder the store knows; none of them has contents.
    fn is_stored_folder(&self, id: &FileId) -> Result<bool, CoreError> {
        if id.as_str() == ROOT_CONTAINER {
            return Ok(true);
        }
        let stored = self.store.item(id).map_err(from_store)?;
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
        let question = &Question::new(Needs::WriteInto(&parent));
        let created = cancel
            .run(async {
                let created = if is_folder {
                    let parent = &parent;
                    self.session
                        .with_client(|c| async move {
                            question.forget();
                            Ok(c.create_folder(parent, name, Some(question)).await?)
                        })
                        .await
                } else {
                    let local_path = content_path.ok_or_else(|| CoreError::internal("a new file needs content"))?;
                    let request = UploadRequest {
                        local_path: local_path.to_owned(),
                        parent: parent.clone(),
                        name: name.to_owned(),
                        modified_time,
                    };
                    self.upload(&request, &transfer, Some(question)).await
                };
                self.or_permission_denied(created, question.needs(), question.granted()).await
            })
            .await?;
        self.record_local(LocalMutation::Upserted(created.clone()))?;
        if is_folder && self.store.item(&created.file_id).map_err(from_store)?.is_some() {
            self.store.record_enumeration(&created.file_id, &[]).map_err(from_store)?;
        }
        Ok(fp_item(&created))
    }

    /// With a `question`, `syno-drive` asks it before its re-login.
    async fn upload(
        &self,
        request: &UploadRequest,
        transfer: &Transfer<'_>,
        question: Option<&Question<'_>>,
    ) -> Result<Item, CoreError> {
        let journal = &self.store;
        self.session
            .with_client(|c| async move {
                let doubt = question.map(|question| {
                    question.forget();
                    question as &dyn ExpiryDoubt
                });
                Ok(c.upload(request.clone(), journal, transfer, doubt).await?)
            })
            .await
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
                    let outcome =
                        self.session.with_client(|c| async move { Ok(c.move_to(id_ref, new_parent).await?) }).await?;
                    if let TaskOutcome::Failed { errors } = outcome {
                        let refused = Err(from_task_errors(&errors));
                        return self.or_permission_denied(refused, Needs::WriteInto(new_parent), None).await;
                    }
                }
                if let Some(new_name) = &changes.new_name {
                    let question = &Question::new(Needs::Rename(id_ref));
                    let renamed = self
                        .session
                        .with_client(|c| async move {
                            question.forget();
                            Ok(c.rename(id_ref, new_name, Some(question)).await?)
                        })
                        .await;
                    self.or_permission_denied(renamed, question.needs(), question.granted()).await?;
                }
                if changes.content {
                    let local_path = content_path.ok_or_else(|| CoreError::internal("new content has no file"))?;
                    let current = self.session.with_client(|c| async move { Ok(c.get(id_ref).await?) }).await?;
                    let request = UploadRequest {
                        local_path: local_path.to_owned(),
                        parent: current.parent_id,
                        name: current.name,
                        modified_time,
                    };
                    self.upload(&request, &transfer, None).await?;
                }
                self.session.with_client(|c| async move { Ok(c.get(id_ref).await?) }).await
            })
            .await?;
        self.record_local(LocalMutation::Upserted(item.clone()))?;
        Ok(fp_item(&item))
    }

    /// Moves to the NAS recycle bin. An item that is already gone counts as deleted.
    pub(crate) async fn delete_item(&self, id: &str, cancel: &CancelToken) -> Result<(), CoreError> {
        let id = FileId::new(id);
        self.refuse_roots(&id)?;
        let id_ref = &id;
        let outcome = cancel
            .run(self.session.with_client(|c| async move {
                match c.delete(id_ref).await {
                    Ok(outcome) => Ok(Some(outcome)),
                    Err(DriveError::NotFound) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }))
            .await?;
        if let Some(TaskOutcome::Failed { errors }) = outcome {
            return Err(from_task_errors(&errors));
        }
        self.record_local(LocalMutation::Deleted(id))
    }

    /// A `Files` 1002 becomes `PermissionDenied` when the NAS says that the account lacks the
    /// capability the write needed. `granted` is the answer `syno-drive` got before its re-login;
    /// without one, a `get` asks now, and a `get` that fails keeps the original error.
    async fn or_permission_denied<T>(
        &self,
        result: Result<T, CoreError>,
        needs: Needs<'_>,
        granted: Option<bool>,
    ) -> Result<T, CoreError> {
        let error = match result {
            Err(error) if may_be_permission(&error) => error,
            other => return other,
        };
        let denied = match granted {
            Some(granted) => !granted,
            None => {
                let item = needs.item();
                let asked = self.session.with_client(|c| async move { Ok(c.get(item).await?) }).await;
                asked.is_ok_and(|fresh| !needs.granted_by(&fresh.capabilities))
            }
        };
        Err(if denied { CoreError::PermissionDenied } else { error })
    }

    /// A change made here drops every prefetched result before the store records it.
    fn record_local(&self, mutation: LocalMutation) -> Result<(), CoreError> {
        self.prefetcher.clear();
        self.store.apply_local_mutation(mutation).map_err(from_store)
    }

    /// The domain root holds only the views, and a view root cannot be renamed, moved or deleted.
    fn refuse_roots(&self, id: &FileId) -> Result<(), CoreError> {
        if id.as_str() == ROOT_CONTAINER {
            return Err(CoreError::NotPermitted);
        }
        match self.store.item(id).map_err(from_store)? {
            Some((item, _)) if is_view_root(&item) => Err(CoreError::NotPermitted),
            _ => Ok(()),
        }
    }

    pub(crate) async fn sign_in(&self, otp: Option<String>) -> Result<SignInResult, CoreError> {
        self.session.sign_in(otp).await
    }

    pub(crate) async fn poll_once(&self) -> Result<PollSummary, CoreError> {
        let poller = &self.poller;
        self.connection.clear_route();
        let report = self.session.with_client(|_| async move { Ok(poller.poll_once().await?) }).await?;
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
        if !self.store.reconcile_due(now).map_err(from_store)? {
            return Ok(None);
        }
        let poller = &self.poller;
        let report = self.session.with_client(|_| async move { Ok(poller.reconcile(now).await?) }).await?;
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
        let session = self.session.take();
        let stop = async {
            self.prefetcher.stop().await;
            if let Some(client) = session {
                self.session.logout(client).await;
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
}

impl<D: DriveWrite + DriveQuota + 'static> Core<D> {
    pub(crate) async fn storage_quota(&self) -> Result<Option<StorageQuota>, CoreError> {
        let quota = self.session.with_client(|c| async move { Ok(c.quota().await?) }).await?;
        Ok(quota.map(StorageQuota::from))
    }
}
