//! `syno-drive`'s `Transport` over a `syno-connect` `Connector`, plus the production `Login`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use drive_model::DriveError;
use syno_connect::{
    ConnectError, Connector, ConnectorConfig, HttpsProber, HttpsServClient, Prober, RelayPolicy, RelaySource, Route,
    ServClient, Target,
};
use syno_drive::{Channels, Credentials, DeviceToken, DriveClient, DriveConfig, Session, SystemClock, Transport};

use crate::backend::{ConnectionState, Login};

const LOGOUT_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Default)]
struct Seen {
    error: Option<ConnectError>,
    route: Option<Route>,
}

/// Builds its `Connector` on first use: `Connector::new` reads the current tokio runtime, and
/// `SynCore::new` runs outside one.
pub struct ConnectorTransport {
    target: Target,
    relay_policy: Mutex<RelayPolicy>,
    relay: Option<Arc<RelaySource>>,
    serv: Arc<dyn ServClient>,
    prober: Arc<dyn Prober>,
    connector: OnceLock<Connector>,
    seen: Mutex<Seen>,
}

impl ConnectorTransport {
    /// With `relay_file`, connections go through the relay that file names (spec 2611.0008).
    /// The file is not read here.
    pub fn new(target: Target, relay_policy: RelayPolicy, relay_file: Option<PathBuf>) -> Self {
        Self::with_clients(
            target,
            relay_policy,
            relay_file,
            Arc::new(HttpsServClient::new(Vec::new())),
            Arc::new(HttpsProber::new(Vec::new())),
        )
    }

    pub(crate) fn with_clients(
        target: Target,
        relay_policy: RelayPolicy,
        relay_file: Option<PathBuf>,
        serv: Arc<dyn ServClient>,
        prober: Arc<dyn Prober>,
    ) -> Self {
        Self {
            target,
            relay_policy: Mutex::new(relay_policy),
            relay: relay_file.map(|path| Arc::new(RelaySource::new(path))),
            serv,
            prober,
            connector: OnceLock::new(),
            seen: Mutex::new(Seen::default()),
        }
    }

    fn connector(&self) -> &Connector {
        self.connector.get_or_init(|| {
            let cfg = ConnectorConfig {
                relay_policy: *self.policy(),
                relay: self.relay.clone(),
                ..ConnectorConfig::default()
            };
            Connector::new(self.target.clone(), cfg, self.serv.clone(), self.prober.clone())
        })
    }

    fn policy(&self) -> std::sync::MutexGuard<'_, RelayPolicy> {
        self.relay_policy.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every address the HostApp's relay may connect to for this target. Must run inside a
    /// tokio runtime.
    pub(crate) async fn relay_targets(&self) -> Vec<(String, u16)> {
        self.connector().relay_targets().await
    }

    /// Whether connections currently go through the relay; answers before the `Connector` exists.
    pub(crate) fn uses_relay(&self) -> bool {
        self.relay.as_ref().and_then(|source| source.current()).is_some()
    }
}

#[async_trait]
impl Transport for ConnectorTransport {
    /// `DriveError` has no relay or certificate variants, so the `ConnectError` is kept for `Core`.
    async fn current(&self) -> Result<Channels, DriveError> {
        let connector = self.connector();
        match connector.endpoint().await {
            Ok(endpoint) => {
                *self.seen() = Seen { error: None, route: Some(endpoint.route) };
                Ok(Channels {
                    base_url: endpoint.base_url.clone(),
                    control: connector.control_client(&endpoint),
                    transfer: connector.transfer_client(&endpoint),
                })
            }
            Err(e) => {
                let detail = e.to_string();
                self.seen().error = Some(e);
                Err(DriveError::Network(detail))
            }
        }
    }

    fn report_success(&self) {
        if let Some(connector) = self.connector.get() {
            connector.report_success();
        }
    }

    fn report_failure(&self) {
        if let Some(connector) = self.connector.get() {
            connector.report_failure();
        }
    }
}

impl ConnectionState for ConnectorTransport {
    fn last_error(&self) -> Option<ConnectError> {
        self.seen().error.clone()
    }

    fn clear_route(&self) {
        self.seen().route = None;
    }

    fn route(&self) -> Option<Route> {
        self.seen().route
    }

    fn set_relay_policy(&self, policy: RelayPolicy) {
        *self.policy() = policy;
        if let Some(connector) = self.connector.get() {
            connector.set_relay_policy(policy);
        }
    }

    fn network_changed(&self) {
        if let Some(connector) = self.connector.get() {
            connector.network_changed();
        }
    }
}

/// Logs in over `transport` with the default `DriveConfig`; a new `DeviceToken` when `otp` is given.
pub async fn connect_drive(
    transport: Arc<ConnectorTransport>,
    credentials: Credentials,
    otp: Option<String>,
) -> Result<(DriveClient, Option<DeviceToken>), DriveError> {
    let transport: Arc<dyn Transport> = transport;
    let (session, device) = Session::connect(transport, credentials, otp).await?;
    Ok((DriveClient::new(session, DriveConfig::default(), Arc::new(SystemClock)), device))
}

/// `Session::connect` + `DriveClient` over a `ConnectorTransport`.
pub struct SessionLogin {
    pub transport: Arc<ConnectorTransport>,
}

#[async_trait]
impl Login<DriveClient> for SessionLogin {
    async fn login(
        &self,
        credentials: &Credentials,
        otp: Option<String>,
    ) -> Result<(DriveClient, Option<DeviceToken>), DriveError> {
        connect_drive(self.transport.clone(), credentials.clone(), otp).await
    }

    /// `DriveClient::logout` needs the only handle, so this waits until calls that still hold the
    /// client finish. `Core::shutdown` bounds the wait.
    async fn logout(&self, client: Arc<DriveClient>) {
        if Arc::strong_count(&client) > 1 {
            tracing::info!("logout waits for calls that still use the session");
        }
        let mut client = client;
        let owned = loop {
            match Arc::try_unwrap(client) {
                Ok(owned) => break owned,
                Err(shared) => {
                    client = shared;
                    tokio::time::sleep(LOGOUT_RETRY).await;
                }
            }
        };
        if let Err(e) = owned.logout().await {
            tracing::info!(error = %e, "logout failed");
        }
    }
}
