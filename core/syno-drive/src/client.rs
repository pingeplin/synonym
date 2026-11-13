use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use drive_model::{
    DriveError, DriveQuota, DriveRead, DriveWrite, ExpiryDoubt, FileId, Item, Progress, Quota, TaskOutcome,
    UploadJournal, UploadRequest, View,
};

use crate::auth::Session;
use crate::clock::{Clock, SystemClock};
use crate::config::DriveConfig;
use crate::files::{self, id_path};
use crate::login::{Credentials, DeviceToken};
use crate::transport::Transport;
use crate::upload::UploadStatsBook;

pub struct DriveClient {
    pub(crate) session: Session,
    pub(crate) cfg: DriveConfig,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) uploads: UploadStatsBook,
}

impl DriveClient {
    pub fn new(session: Session, cfg: DriveConfig, clock: Arc<dyn Clock>) -> Self {
        Self { session, cfg, clock, uploads: UploadStatsBook::default() }
    }

    /// Logs in over `transport` with the default `DriveConfig`; a new `DeviceToken` when `otp` is given.
    pub async fn connect(
        transport: Arc<dyn Transport>,
        credentials: Credentials,
        otp: Option<String>,
    ) -> Result<(Self, Option<DeviceToken>), DriveError> {
        let (session, device) = Session::connect(transport, credentials, otp).await?;
        Ok((Self::new(session, DriveConfig::default(), Arc::new(SystemClock)), device))
    }

    pub async fn logout(self) -> Result<(), DriveError> {
        self.session.logout().await
    }
}

#[async_trait]
impl DriveRead for DriveClient {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        files::list_views(&self.session, self.cfg.list_page_size).await
    }

    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        files::list(&self.session, self.cfg.list_page_size, folder).await
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        files::get(&self.session, &id_path(id)).await
    }
}

#[async_trait]
impl DriveQuota for DriveClient {
    async fn quota(&self) -> Result<Option<Quota>, DriveError> {
        crate::quota::quota(&self.session).await
    }
}

#[async_trait]
impl DriveWrite for DriveClient {
    async fn download(&self, id: &FileId, dest: &Path, progress: &dyn Progress) -> Result<(), DriveError> {
        self.download_impl(id, dest, progress).await
    }

    async fn upload(
        &self,
        req: UploadRequest,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError> {
        self.upload_impl(req, journal, progress, doubt).await
    }

    async fn create_folder(
        &self,
        parent: &FileId,
        name: &str,
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError> {
        files::create_folder(&self.session, parent, name, doubt).await
    }

    async fn rename(&self, id: &FileId, name: &str, doubt: Option<&dyn ExpiryDoubt>) -> Result<Item, DriveError> {
        files::rename(&self.session, id, name, doubt).await
    }

    async fn move_to(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError> {
        self.move_impl(id, new_parent).await
    }

    async fn delete(&self, id: &FileId) -> Result<TaskOutcome, DriveError> {
        self.delete_impl(id).await
    }
}
