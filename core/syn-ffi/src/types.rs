//! Records and enums crossing the UniFFI boundary (spec 2611.0006, Interface Contract).

use std::fmt;

use drive_model::Quota;
use secrecy::SecretString;
use syno_connect::{RelayPolicy, Route, Sha256, Target};
use syno_drive::{Credentials, DEFAULT_DEVICE_NAME, DeviceToken};

use crate::CoreError;

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CoreConfig {
    pub target: ConnectTarget,
    pub account: String,
    /// The SQLite file in the App Group container.
    pub store_path: String,
    pub relay_policy: RelayChoice,
    pub page_size: u32,
    /// The HostApp's `relay.json`. The extension passes it; the HostApp passes `None`, so its
    /// own connections never use the relay.
    pub relay_file: Option<String>,
}

#[derive(uniffi::Enum, Clone, PartialEq, Eq)]
pub enum ConnectTarget {
    QuickConnect { id: String },
    Direct { host: String, port: u16, trusted_sha256: Option<String> },
}

impl fmt::Debug for ConnectTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectTarget::QuickConnect { .. } => f.write_str("QuickConnect { .. }"),
            ConnectTarget::Direct { port, trusted_sha256, .. } => f
                .debug_struct("Direct")
                .field("port", port)
                .field("pinned", &trusted_sha256.is_some())
                .finish_non_exhaustive(),
        }
    }
}

impl ConnectTarget {
    /// `trusted_sha256` must be 64 hex digits, either case, without separators.
    pub(crate) fn to_target(&self) -> Result<Target, CoreError> {
        Ok(match self {
            ConnectTarget::QuickConnect { id } => Target::QuickConnect { id: id.clone() },
            ConnectTarget::Direct { host, port, trusted_sha256 } => Target::Direct {
                host: host.clone(),
                port: *port,
                trusted_sha256: trusted_sha256.as_deref().map(parse_sha256).transpose()?,
            },
        })
    }
}

fn parse_sha256(text: &str) -> Result<Sha256, CoreError> {
    let invalid = || CoreError::Internal { detail: "trusted_sha256 is not 64 hex digits".into() };
    if text.len() != 64 {
        return Err(invalid());
    }
    let bytes = hex::decode(text).map_err(|_| invalid())?;
    bytes.try_into().map_err(|_| invalid())
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayChoice {
    Ask,
    Allow,
    Deny,
}

impl From<RelayChoice> for RelayPolicy {
    fn from(choice: RelayChoice) -> Self {
        match choice {
            RelayChoice::Ask => RelayPolicy::Ask,
            RelayChoice::Allow => RelayPolicy::Allow,
            RelayChoice::Deny => RelayPolicy::Deny,
        }
    }
}

/// One address the HostApp's relay may connect to.
#[derive(uniffi::Record, Clone, PartialEq, Eq)]
pub struct RelayTarget {
    pub host: String,
    pub port: u16,
}

impl fmt::Debug for RelayTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayTarget").field("port", &self.port).finish_non_exhaustive()
    }
}

#[derive(uniffi::Record, Clone, PartialEq, Eq)]
pub struct Secrets {
    pub password: String,
    pub device_name: Option<String>,
    pub did: Option<String>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("password", &"[REDACTED]")
            .field("device_name", &self.device_name)
            .field("did", &self.did.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl Secrets {
    /// `did` decides whether there is a device token; `device_name` alone is ignored.
    pub(crate) fn credentials(&self, account: &str) -> Credentials {
        let device = self.did.as_ref().map(|did| DeviceToken {
            device_name: self.device_name.clone().unwrap_or_else(|| DEFAULT_DEVICE_NAME.to_owned()),
            did: SecretString::from(did.clone()),
        });
        Credentials { account: account.to_owned(), password: SecretString::from(self.password.clone()), device }
    }
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FpItem {
    /// `file_id`; the domain root is `ROOT_CONTAINER`.
    pub id: String,
    pub parent_id: String,
    pub name: String,
    pub is_folder: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified_time: i64,
    /// `Item.hash` as UTF-8 bytes.
    pub content_version: Vec<u8>,
    /// `ItemVersion.metadata`, 8 bytes big-endian.
    pub metadata_version: Vec<u8>,
    pub capabilities: FpCapabilities,
}

#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FpCapabilities {
    pub read: bool,
    pub write: bool,
    pub rename: bool,
    pub reparent: bool,
    pub delete: bool,
    pub add_sub_items: bool,
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FpPage {
    pub items: Vec<FpItem>,
    pub next_page: Option<Vec<u8>>,
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FpChanges {
    pub updated: Vec<FpItem>,
    pub deleted: Vec<String>,
    pub next_anchor: Vec<u8>,
}

#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct FpModify {
    pub new_parent: Option<String>,
    pub new_name: Option<String>,
    pub content: bool,
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub item: FpItem,
    pub path: String,
}

/// How the connection reaches the NAS; one variant for each `syno_connect::Route`.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionRoute {
    LanSmartDns,
    LanIp,
    Ddns,
    WanSmartDns,
    WanIp,
    Relay,
    Direct,
}

impl From<Route> for ConnectionRoute {
    fn from(route: Route) -> Self {
        match route {
            Route::LanSmartDns => ConnectionRoute::LanSmartDns,
            Route::LanIp => ConnectionRoute::LanIp,
            Route::Ddns => ConnectionRoute::Ddns,
            Route::WanSmartDns => ConnectionRoute::WanSmartDns,
            Route::WanIp => ConnectionRoute::WanIp,
            Route::Relay => ConnectionRoute::Relay,
            Route::Direct => ConnectionRoute::Direct,
        }
    }
}

#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollSummary {
    pub journal_added: u32,
    pub requests: u32,
    pub failed_views: u32,
    /// The route of the latest successful `endpoint()` in this poll.
    pub route: Option<ConnectionRoute>,
}

/// What the NAS administrator allows this account and what it uses, in megabytes (spec 2611.0004).
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageQuota {
    /// 0 means that no quota is set.
    pub quota_mb: u64,
    pub used_mb: u64,
}

impl From<Quota> for StorageQuota {
    fn from(quota: Quota) -> Self {
        StorageQuota { quota_mb: quota.quota_mb, used_mb: quota.used_mb }
    }
}

#[derive(uniffi::Record, Clone, PartialEq, Eq)]
pub struct SignInResult {
    pub device_name: Option<String>,
    pub did: Option<String>,
}

impl fmt::Debug for SignInResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInResult")
            .field("device_name", &self.device_name)
            .field("did", &self.did.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}
