//! The HostApp's loopback CONNECT relay (spec 2611.0008): its address and token, read from
//! the `relay.json` that the HostApp writes into the App Group container.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use reqwest::header::HeaderValue;
use serde_json::Value;

const TOKEN_LEN: usize = 32;
const PORT_CHECK_TIMEOUT: Duration = Duration::from_secs(1);

/// `127.0.0.1:<port>` and the token the relay expects in `Proxy-Authorization`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RelayEndpoint {
    port: u16,
    token: [u8; TOKEN_LEN],
}

impl RelayEndpoint {
    pub fn new(port: u16, token: [u8; TOKEN_LEN]) -> Self {
        Self { port, token }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// `Bearer <64 lowercase hex>`, marked sensitive.
    pub(crate) fn authorization(&self) -> HeaderValue {
        let mut value =
            HeaderValue::from_str(&format!("Bearer {}", hex::encode(self.token))).expect("hex is a valid header value");
        value.set_sensitive(true);
        value
    }

    /// Whether nothing listens on the port any more: a connection is refused. A connection
    /// that succeeds or times out does not count.
    pub(crate) fn is_refused(&self) -> bool {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        match TcpStream::connect_timeout(&address, PORT_CHECK_TIMEOUT) {
            Ok(_) => false,
            Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
        }
    }

    fn parse(text: &[u8]) -> Option<RelayEndpoint> {
        let json: Value = serde_json::from_slice(text).ok()?;
        let port = json.get("port")?.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|&p| p != 0)?;
        let hex_token = json.get("token")?.as_str()?;
        let mut token = [0u8; TOKEN_LEN];
        hex::decode_to_slice(hex_token, &mut token).ok()?;
        Some(RelayEndpoint { port, token })
    }
}

impl fmt::Debug for RelayEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayEndpoint").field("port", &self.port).field("token", &"[REDACTED]").finish()
    }
}

#[derive(Default)]
struct SourceState {
    /// Modification time and size of the file at the last read.
    seen: Option<(SystemTime, u64)>,
    value: Option<RelayEndpoint>,
    dead: Option<RelayEndpoint>,
}

/// Reads `relay.json` again only when its modification time or size changed.
pub struct RelaySource {
    path: PathBuf,
    state: Mutex<SourceState>,
}

impl RelaySource {
    /// Does not read the file.
    pub fn new(path: PathBuf) -> Self {
        Self { path, state: Mutex::new(SourceState::default()) }
    }

    /// The relay in the file; `None` when the file is missing, invalid, or holds a relay
    /// marked dead.
    pub fn current(&self) -> Option<RelayEndpoint> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let stamp = std::fs::metadata(&self.path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        match stamp {
            None => {
                state.seen = None;
                state.value = None;
            }
            Some(stamp) if state.seen != Some(stamp) => {
                state.seen = Some(stamp);
                state.value = self.read();
                if state.value.is_some() && state.value != state.dead {
                    state.dead = None;
                }
            }
            Some(_) => {}
        }
        state.value.clone().filter(|value| state.dead.as_ref() != Some(value))
    }

    /// `current()` returns `None` for this relay until the file holds another port or token.
    pub(crate) fn mark_dead(&self, relay: &RelayEndpoint) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.dead = Some(relay.clone());
    }

    fn read(&self) -> Option<RelayEndpoint> {
        let text = std::fs::read(&self.path).ok()?;
        let parsed = RelayEndpoint::parse(&text);
        if parsed.is_none() {
            tracing::warn!("relay file is not valid; connecting directly");
        }
        parsed
    }
}

impl fmt::Debug for RelaySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelaySource").finish_non_exhaustive()
    }
}
