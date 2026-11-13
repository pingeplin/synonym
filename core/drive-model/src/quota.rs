use async_trait::async_trait;

use crate::DriveError;

/// What the NAS administrator allows one account, and what the account uses, in megabytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    /// 0 means that no quota is set.
    pub quota_mb: u64,
    pub used_mb: u64,
}

#[async_trait]
pub trait DriveQuota: Send + Sync {
    /// The quota of the account's home; `None` when the NAS does not report one.
    async fn quota(&self) -> Result<Option<Quota>, DriveError>;
}
