use std::fmt;

use url::Url;

pub type Sha256 = [u8; 32];

#[derive(Clone, PartialEq, Eq)]
pub enum Target {
    QuickConnect { id: String },
    Direct { host: String, port: u16, trusted_sha256: Option<Sha256> },
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::QuickConnect { .. } => f.write_str("QuickConnect { .. }"),
            Target::Direct { port, trusted_sha256, .. } => f
                .debug_struct("Direct")
                .field("port", port)
                .field("pinned", &trusted_sha256.is_some())
                .finish_non_exhaustive(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    LanSmartDns,
    LanIp,
    Ddns,
    WanSmartDns,
    WanIp,
    Relay,
    Direct,
}

/// Whether the relay group may be used. On the relay route Synology's servers end TLS
/// and can read credentials and file contents, so the user must agree first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RelayPolicy {
    /// Return `RelayConsentRequired` instead of sending `request_tunnel` or probing a relay.
    #[default]
    Ask,
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TlsPolicy {
    SystemRoots,
    Pinned(Vec<Sha256>),
    SystemRootsThenPinned(Vec<Sha256>),
}

impl TlsPolicy {
    pub(crate) fn pins(&self) -> &[Sha256] {
        match self {
            TlsPolicy::SystemRoots => &[],
            TlsPolicy::Pinned(pins) | TlsPolicy::SystemRootsThenPinned(pins) => pins,
        }
    }

    pub(crate) fn uses_system_roots(&self) -> bool {
        !matches!(self, TlsPolicy::Pinned(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Candidate {
    pub route: Route,
    pub base_url: Url,
    pub tls: TlsPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub route: Route,
    pub base_url: Url,
    pub tls: TlsPolicy,
    pub server_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PingPong {
    pub success: bool,
    pub ezid: String,
}
