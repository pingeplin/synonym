use async_trait::async_trait;
use serde::Deserialize;

use crate::error::ConnectError;
use crate::http::read_json;
use crate::model::{Candidate, PingPong, Route};
use crate::relay::RelayEndpoint;
use crate::tls::{CertObserver, ClientOptions, observed_http_client};

pub(crate) const PINGPONG_PATH: &str = "/webman/pingpong.cgi?action=cors&quickconnect=true";

#[async_trait]
pub trait Prober: Send + Sync {
    /// GET {base_url}/webman/pingpong.cgi?action=cors&quickconnect=true, through `relay`
    /// when it is given.
    async fn pingpong(&self, c: &Candidate, relay: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError>;
}

/// Default `Prober`. Verifies the server with `c.tls` plus `extra_roots`.
/// For `Route::Direct`, a rejected certificate becomes `CertificateUntrusted`
/// (no pins) or `CertificateChanged` (pins present).
pub struct HttpsProber {
    extra_roots: Vec<Vec<u8>>,
}

impl HttpsProber {
    pub fn new(extra_roots: Vec<Vec<u8>>) -> Self {
        Self { extra_roots }
    }
}

#[derive(Deserialize)]
struct PingPongReply {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    ezid: String,
}

#[async_trait]
impl Prober for HttpsProber {
    async fn pingpong(&self, c: &Candidate, relay: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        let (client, observer) = observed_http_client(&c.tls, &self.extra_roots, ClientOptions::default(), relay);
        let url = c
            .base_url
            .join(PINGPONG_PATH)
            .map_err(|e| ConnectError::Network(e.to_string()))?;
        let response = match client.get(url).send().await {
            Ok(response) => response,
            Err(e) => return Err(certificate_error(c, &observer).unwrap_or_else(|| e.into())),
        };
        let reply: PingPongReply = read_json(response, "pingpong").await?;
        Ok(PingPong { success: reply.success, ezid: reply.ezid })
    }
}

fn certificate_error(c: &Candidate, observer: &CertObserver) -> Option<ConnectError> {
    if c.route != Route::Direct {
        return None;
    }
    let actual = observer.rejected_leaf_sha256()?;
    Some(match c.tls.pins().first() {
        Some(&expected) => ConnectError::CertificateChanged { expected, actual },
        None => ConnectError::CertificateUntrusted { sha256: actual },
    })
}
