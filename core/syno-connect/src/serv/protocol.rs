use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ConnectError;

pub(crate) const GLOBAL_HOST: &str = "global.quickconnect.to";
const SERVICE_ID: &str = "dsm_https";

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
