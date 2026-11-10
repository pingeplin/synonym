use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use md5::{Digest, Md5};
use serde_json::Value;
use syno_connect::{
    Candidate, ConnectError, Connector, ConnectorConfig, PingPong, Prober, RelayEndpoint, RelayPolicy, ServClient, Target,
};
use tokio::time::Instant;

pub fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn md5_hex(text: &str) -> String {
    hex::encode(Md5::digest(text.as_bytes()))
}

pub fn server_id(info: &Value) -> String {
    info["server"]["serverID"].as_str().unwrap().to_owned()
}

/// A pingpong reply that proves the identity of the server with this serverID.
pub fn pong_for(server_id: &str) -> Result<PingPong, ConnectError> {
    Ok(PingPong { success: true, ezid: md5_hex(server_id) })
}

pub fn refused() -> Result<PingPong, ConnectError> {
    Err(ConnectError::Network("connection refused".into()))
}

type ServHandler = Box<dyn Fn(usize, &str, &Value) -> Result<Value, ConnectError> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ServCall {
    pub host: String,
    pub body: Value,
    pub at: Instant,
    pub relay: Option<RelayEndpoint>,
}

impl ServCall {
    pub fn command(&self) -> &str {
        self.body["command"].as_str().unwrap_or_default()
    }
}

/// A `ServClient` that answers from a closure `(call index, host, body)` and records every call.
pub struct FakeServ {
    handler: ServHandler,
    calls: Mutex<Vec<ServCall>>,
}

impl FakeServ {
    pub fn new(handler: impl Fn(usize, &str, &Value) -> Result<Value, ConnectError> + Send + Sync + 'static) -> Arc<FakeServ> {
        Arc::new(FakeServ { handler: Box::new(handler), calls: Mutex::new(Vec::new()) })
    }

    /// Answers every `get_server_info` with `info`; any other command fails.
    pub fn info(info: Value) -> Arc<FakeServ> {
        FakeServ::new(move |_, _, body| match body["command"].as_str() {
            Some("get_server_info") => Ok(info.clone()),
            _ => Err(ConnectError::Network("unexpected command".into())),
        })
    }

    pub fn calls(&self) -> Vec<ServCall> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, command: &str) -> usize {
        self.calls().iter().filter(|c| c.command() == command).count()
    }
}

#[async_trait]
impl ServClient for FakeServ {
    async fn post(&self, host: &str, body: Value, relay: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        let index = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(ServCall { host: host.to_owned(), body: body.clone(), at: Instant::now(), relay: relay.cloned() });
            calls.len() - 1
        };
        (self.handler)(index, host, &body)
    }
}

pub enum Probe {
    After(Duration, Result<PingPong, ConnectError>),
    Never,
}

impl Probe {
    pub fn now(result: Result<PingPong, ConnectError>) -> Probe {
        Probe::After(Duration::ZERO, result)
    }
}

#[derive(Debug, Clone)]
pub struct ProbeCall {
    pub candidate: Candidate,
    pub at: Instant,
    pub relay: Option<RelayEndpoint>,
}

type ProbeHandler = Box<dyn Fn(&Candidate) -> Probe + Send + Sync>;

/// A `Prober` that answers from a closure and records every call with its start time.
pub struct FakeProber {
    handler: ProbeHandler,
    calls: Mutex<Vec<ProbeCall>>,
}

impl FakeProber {
    pub fn new(handler: impl Fn(&Candidate) -> Probe + Send + Sync + 'static) -> Arc<FakeProber> {
        Arc::new(FakeProber { handler: Box::new(handler), calls: Mutex::new(Vec::new()) })
    }

    pub fn calls(&self) -> Vec<ProbeCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Prober for FakeProber {
    async fn pingpong(&self, c: &Candidate, relay: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        self.calls.lock().unwrap().push(ProbeCall { candidate: c.clone(), at: Instant::now(), relay: relay.cloned() });
        match (self.handler)(c) {
            Probe::After(delay, result) => {
                tokio::time::sleep(delay).await;
                result
            }
            Probe::Never => std::future::pending().await,
        }
    }
}

pub fn quickconnect(id: &str) -> Target {
    Target::QuickConnect { id: id.to_owned() }
}

/// A connector with the default config, so `RelayPolicy::Ask`.
pub fn connector(target: Target, serv: Arc<FakeServ>, prober: Arc<FakeProber>) -> Connector {
    Connector::new(target, ConnectorConfig::default(), serv, prober)
}

pub fn connector_with_relay(target: Target, serv: Arc<FakeServ>, prober: Arc<FakeProber>, relay_policy: RelayPolicy) -> Connector {
    Connector::new(target, ConnectorConfig { relay_policy, ..ConnectorConfig::default() }, serv, prober)
}

pub fn host_of(c: &Candidate) -> String {
    c.base_url.host_str().unwrap().to_owned()
}
