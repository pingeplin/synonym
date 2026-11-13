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

/// A caller's doubt that a code means an expired session: the NAS gives some codes to a
/// logged-out session and to other refusals alike. A client that gets such a code for the first
/// time reads `witness` on the same session, without a re-login. When the read succeeds and
/// `explains` is true, the client returns the code at once. Otherwise it logs in again once and
/// resends once, as it does without a doubt.
pub trait ExpiryDoubt: Send + Sync {
    fn witness(&self) -> &FileId;
    /// Whether the fresh `witness` explains the code without an expired session.
    fn explains(&self, witness: &Item) -> bool;
}

#[async_trait]
pub trait DriveWrite: DriveRead {
    async fn download(&self, id: &FileId, dest: &Path, progress: &dyn Progress) -> Result<(), DriveError>;
    async fn upload(
        &self,
        req: UploadRequest,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError>;
    async fn create_folder(
        &self,
        parent: &FileId,
        name: &str,
        doubt: Option<&dyn ExpiryDoubt>,
    ) -> Result<Item, DriveError>;
    async fn rename(&self, id: &FileId, name: &str, doubt: Option<&dyn ExpiryDoubt>) -> Result<Item, DriveError>;
    async fn move_to(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError>;
    /// Moves the item to the NAS recycle bin (`permanent=false`).
    async fn delete(&self, id: &FileId) -> Result<TaskOutcome, DriveError>;
}
