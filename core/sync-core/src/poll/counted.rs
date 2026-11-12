use std::sync::atomic::{AtomicU32, Ordering};

use drive_model::{DriveError, DriveRead, FileId, Item, View};

/// Counts every request sent to the NAS, including the ones that fail.
pub(super) struct Counted<'a, D> {
    api: &'a D,
    requests: AtomicU32,
}

impl<'a, D: DriveRead> Counted<'a, D> {
    pub fn new(api: &'a D) -> Self {
        Self { api, requests: AtomicU32::new(0) }
    }

    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }

    fn count(&self) {
        self.requests.fetch_add(1, Ordering::Relaxed);
    }

    pub async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.count();
        self.api.list_views().await
    }

    pub async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.count();
        self.api.list(folder).await
    }

    pub async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.count();
        self.api.get(id).await
    }
}
