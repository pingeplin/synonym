use std::path::Path;

use async_trait::async_trait;

use crate::{DriveError, FileId, Item, Progress, TaskOutcome, UploadJournal, UploadRequest, View};

#[async_trait]
pub trait DriveRead: Send + Sync {
    /// My Drive plus every team folder.
    async fn list_views(&self) -> Result<Vec<View>, DriveError>;
    /// All children; paging is internal.
    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError>;
    async fn get(&self, id: &FileId) -> Result<Item, DriveError>;
}

#[async_trait]
pub trait DriveWrite: DriveRead {
    async fn download(&self, id: &FileId, dest: &Path, progress: &dyn Progress) -> Result<(), DriveError>;
    async fn upload(
        &self,
        req: UploadRequest,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
    ) -> Result<Item, DriveError>;
    async fn create_folder(&self, parent: &FileId, name: &str) -> Result<Item, DriveError>;
    async fn rename(&self, id: &FileId, name: &str) -> Result<Item, DriveError>;
    async fn move_to(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError>;
    /// Moves the item to the NAS recycle bin (`permanent=false`).
    async fn delete(&self, id: &FileId) -> Result<TaskOutcome, DriveError>;
}
