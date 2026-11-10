use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ConnectError;
use crate::http::read_json;
use crate::model::TlsPolicy;
use crate::relay::RelayEndpoint;
use crate::tls::{ClientOptions, http_client};

pub(crate) const GLOBAL_HOST: &str = "global.quickconnect.to";
const SERVICE_ID: &str = "dsm_https";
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

pub(crate) fn get_server_info_body(id: &str) -> Value {
    json!({
        "version": 1,
        "command": "get_server_info",
        "serverID": id,
        "id": SERVICE_ID,
        "get_ca_fingerprints": true,
    })
}

pub(crate) fn request_tunnel_body(id: &str) -> Value {
    json!({
        "version": 1,
        "command": "request_tunnel",
        "serverID": id,
        "id": SERVICE_ID,
    })
}

/// How a `Serv.php` reply is interpreted.
#[derive(Debug)]
pub(crate) enum Reply {
    Info(Box<ServerInfo>),
    Redirect(String),
    Error { errno: i64, suberrno: Option<i64> },
}

impl Reply {
    pub(crate) fn parse(json: Value) -> Result<Reply, ConnectError> {
        let errno = json.get("errno").and_then(Value::as_i64).unwrap_or(0);
        let suberrno = json.get("suberrno").and_then(Value::as_i64);
        if errno == 4 {
            let first_site = json
                .get("sites")
                .and_then(Value::as_array)
                .and_then(|sites| sites.first())
                .and_then(Value::as_str);
            if let Some(site) = first_site {
                return Ok(Reply::Redirect(site.to_owned()));
            }
        }
        if errno != 0 {
            return Ok(Reply::Error { errno, suberrno });
        }
        serde_json::from_value(json)
            .map(|info| Reply::Info(Box::new(info)))
            .map_err(|e| ConnectError::Network(format!("unexpected Serv.php reply: {e}")))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ServerInfo {
    pub env: Env,
    pub server: Server,
    pub service: Service,
    pub smartdns: SmartDns,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Env {
    pub control_host: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Server {
    #[serde(rename = "serverID", deserialize_with = "string_or_number")]
    pub server_id: Option<String>,
    pub ddns: Option<String>,
    pub fqdn: Option<String>,
    pub external: External,
    pub interface: Vec<Interface>,
    pub ca_fingerprints: Vec<String>,
    pub pingpong_path: Option<String>,
    pub redirect_prefix: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct External {
    pub ip: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Interface {
    pub ip: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Service {
    #[serde(deserialize_with = "port_or_zero")]
    pub port: u16,
    #[serde(deserialize_with = "port_or_zero")]
    pub ext_port: u16,
    pub relay_dn: Option<String>,
    #[serde(deserialize_with = "port_or_zero")]
    pub relay_port: u16,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SmartDns {
    pub lan: Vec<String>,
    pub external: Option<String>,
}

impl Service {
    pub(crate) fn has_relay(&self) -> bool {
        self.relay_port != 0 && present(&self.relay_dn).is_some()
    }
}

/// A field value that carries information: not missing, not empty, not the string "NULL".
pub(crate) fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| is_present(v))
}

pub(crate) fn is_present(value: &str) -> bool {
    !value.is_empty() && value != "NULL"
}

fn string_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

fn port_or_zero<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Ok(Option::<Value>::deserialize(d)?
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(0))
}
