//! What `Core` needs from the network layer, injectable so `Core<D>` is testable without a NAS.

use std::sync::Arc;

use async_trait::async_trait;
use drive_model::DriveError;
use syno_connect::{ConnectError, RelayPolicy};
use syno_drive::{Credentials, DeviceToken};

/// Logs in and out. Production: `Session::connect` + `DriveClient::new`, and `DriveClient::logout`.
#[async_trait]
pub(crate) trait Login<D>: Send + Sync {
    /// Returns a new `DeviceToken` when `otp` is given.
    async fn login(
        &self,
        credentials: &Credentials,
        otp: Option<String>,
    ) -> Result<(D, Option<DeviceToken>), DriveError>;
    async fn logout(&self, client: Arc<D>);
}

/// What `ConnectorTransport` saw. Production: `ConnectorTransport`.
pub(crate) trait ConnectionState: Send + Sync {
    /// Why the latest `endpoint()` failed; `None` after a success.
    fn last_error(&self) -> Option<ConnectError>;
    /// Forgets the route, so `via_relay` describes only the calls after this one.
    fn clear_route(&self);
    /// Whether the latest successful `endpoint()` since `clear_route` used the Synology relay.
    fn via_relay(&self) -> bool;
    fn set_relay_policy(&self, policy: RelayPolicy);
    fn network_changed(&self);
}
