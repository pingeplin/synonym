use async_trait::async_trait;
use drive_model::DriveError;

/// Base URL plus the two HTTP clients. `control` and `transfer` must not share a connection pool.
#[derive(Clone)]
pub struct Channels {
    pub base_url: url::Url,
    pub control: reqwest::Client,
    pub transfer: reqwest::Client,
}

/// Boundary to `syno-connect`. `current` is called before every request because the address may change.
#[async_trait]
pub trait Transport: Send + Sync {
    async fn current(&self) -> Result<Channels, DriveError>;
    fn report_success(&self);
    fn report_failure(&self);
}
