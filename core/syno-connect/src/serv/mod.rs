pub(crate) mod protocol;

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use crate::error::ConnectError;
use crate::http::read_json;
use crate::model::TlsPolicy;
use crate::relay::RelayEndpoint;
use crate::tls::{ClientOptions, http_client};

const SERV_TIMEOUT: Duration = Duration::from_secs(10);

#[async_trait]
pub trait ServClient: Send + Sync {
    /// POST https://{host}/Serv.php. Returns `Ok(json)` for HTTP 200 with a JSON body,
    /// including replies with `errno != 0`. Network, TLS, non-200 and non-JSON replies
    /// return `Err(ConnectError::Network)`. Goes through `relay` when it is given.
    async fn post(&self, host: &str, body: Value, relay: Option<&RelayEndpoint>) -> Result<Value, ConnectError>;
}

/// Default `ServClient`. TLS is always `SystemRoots` plus `extra_roots`. The client is built
/// for the relay of each call; the client of the latest relay value is reused.
pub struct HttpsServClient {
    extra_roots: Vec<Vec<u8>>,
    total: Duration,
    client: Mutex<Option<(Option<RelayEndpoint>, reqwest::Client)>>,
}

impl HttpsServClient {
    /// Total timeout 10 seconds per request.
    pub fn new(extra_roots: Vec<Vec<u8>>) -> Self {
        Self::with_timeout(extra_roots, SERV_TIMEOUT)
    }

    /// Like `new`, with another total timeout per request.
    pub fn with_timeout(extra_roots: Vec<Vec<u8>>, total: Duration) -> Self {
        Self { extra_roots, total, client: Mutex::new(None) }
    }

    fn client(&self, relay: Option<&RelayEndpoint>) -> reqwest::Client {
        let mut slot = self.client.lock().unwrap_or_else(|p| p.into_inner());
        match slot.as_ref() {
            Some((cached, client)) if cached.as_ref() == relay => client.clone(),
            _ => {
                let options = ClientOptions { total: Some(self.total), ..ClientOptions::default() };
                let (client, _) = http_client(&TlsPolicy::SystemRoots, &self.extra_roots, options, relay);
                *slot = Some((relay.cloned(), client.clone()));
                client
            }
        }
    }
}

#[async_trait]
impl ServClient for HttpsServClient {
    async fn post(&self, host: &str, body: Value, relay: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        let response = self
            .client(relay)
            .post(format!("https://{host}/Serv.php"))
            .header(reqwest::header::CONTENT_TYPE, "text/plain")
            .body(body.to_string())
            .send()
            .await?;
        read_json(response, "Serv.php").await
    }
}
