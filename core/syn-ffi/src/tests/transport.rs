//! The real `ConnectorTransport` keeps the `ConnectError` that `Transport::current` cannot return.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use drive_model::DriveError;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use syno_connect::{Candidate, ConnectError, PingPong, Prober, RelayEndpoint, RelayPolicy, Route, ServClient, Target};
use syno_drive::Transport;

use crate::ConnectorTransport;
use crate::backend::ConnectionState;

struct ScriptedProber(Mutex<VecDeque<Result<PingPong, ConnectError>>>);

#[async_trait]
impl Prober for ScriptedProber {
    async fn pingpong(&self, _: &Candidate, _: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        self.0.lock().unwrap().pop_front().expect("a scripted reply")
    }
}

struct NoServ;

#[async_trait]
impl ServClient for NoServ {
    async fn post(&self, _: &str, _: Value, _: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        Err(ConnectError::Network("no QuickConnect in this test".into()))
    }
}

#[tokio::test]
async fn endpoint_failure_is_recorded_and_cleared_by_the_next_success() {
    let untrusted = ConnectError::CertificateUntrusted { sha256: [0x5a; 32] };
    let prober = ScriptedProber(Mutex::new(VecDeque::from([
        Err(untrusted.clone()),
        Ok(PingPong { success: true, ezid: String::new() }),
    ])));
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let transport =
        ConnectorTransport::with_clients(target, RelayPolicy::Ask, None, Arc::new(NoServ), Arc::new(prober));
    let before = transport.last_error();

    let failed = transport.current().await;
    let recorded = transport.last_error();
    let succeeded = transport.current().await;

    assert_eq!(before, None);
    assert!(matches!(failed, Err(DriveError::Network(_))));
    assert_eq!(recorded, Some(untrusted));
    assert_eq!(succeeded.unwrap().base_url.port(), Some(5001));
    assert_eq!(transport.last_error(), None);
    assert_eq!(transport.route(), Some(Route::Direct));
}

#[tokio::test]
async fn s40_real_transport_reports_the_route_of_the_latest_successful_endpoint() {
    let prober = ScriptedProber(Mutex::new(VecDeque::from([Ok(PingPong { success: true, ezid: String::new() })])));
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let transport =
        ConnectorTransport::with_clients(target, RelayPolicy::Ask, None, Arc::new(NoServ), Arc::new(prober));
    let before = transport.route();

    let first = transport.current().await;
    let after_success = transport.route();
    transport.clear_route();
    let after_clear = transport.route();
    let second = transport.current().await;

    assert_eq!(before, None);
    assert!(first.is_ok(), "{:?}", first.err());
    assert_eq!(after_success, Some(Route::Direct));
    assert_eq!(after_clear, None);
    assert!(second.is_ok(), "{:?}", second.err());
    assert_eq!(transport.route(), Some(Route::Direct));
}

#[tokio::test]
async fn s40_real_transport_keeps_no_route_when_the_endpoint_fails_after_a_clear() {
    let prober = ScriptedProber(Mutex::new(VecDeque::from([
        Ok(PingPong { success: true, ezid: String::new() }),
        Err(ConnectError::Network("refused".into())),
    ])));
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let transport =
        ConnectorTransport::with_clients(target, RelayPolicy::Ask, None, Arc::new(NoServ), Arc::new(prober));
    let first = transport.current().await;
    transport.clear_route();
    transport.set_relay_policy(RelayPolicy::Ask);

    let failed = transport.current().await;

    assert!(first.is_ok(), "{:?}", first.err());
    assert!(matches!(failed, Err(DriveError::Network(_))));
    assert_eq!(transport.route(), None);
}

/// QuickConnect where every candidate but the relay is refused; the relay proves the NAS's identity.
struct RelayOnly {
    ezid: String,
}

#[async_trait]
impl Prober for RelayOnly {
    async fn pingpong(&self, c: &Candidate, _: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        match c.route {
            Route::Relay => Ok(PingPong { success: true, ezid: self.ezid.clone() }),
            _ => Err(ConnectError::Network("refused".into())),
        }
    }
}

struct RelayServ {
    info: Value,
}

#[async_trait]
impl ServClient for RelayServ {
    async fn post(&self, _: &str, body: Value, _: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        match body["command"].as_str() {
            Some("get_server_info") => Ok(self.info.clone()),
            _ => Err(ConnectError::Network("unexpected command".into())),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn s40_real_transport_reports_the_relay_route_until_cleared() {
    let mut info: Value =
        serde_json::from_str(include_str!("../../../syno-connect/tests/fixtures/server_info_dev.json")).unwrap();
    info["env"]["control_host"] = json!("ctl.example");
    info["service"]["relay_dn"] = json!("nas.relay.example");
    info["service"]["relay_port"] = json!(443);
    let server_id = info["server"]["serverID"].as_str().unwrap().to_owned();
    let ezid = hex::encode(Md5::digest(server_id.as_bytes()));
    let target = Target::QuickConnect { id: "qc".into() };
    let serv = Arc::new(RelayServ { info });
    let transport =
        ConnectorTransport::with_clients(target, RelayPolicy::Allow, None, serv, Arc::new(RelayOnly { ezid }));

    let channels = transport.current().await;
    let relayed = transport.route();
    transport.clear_route();

    assert!(channels.is_ok(), "{:?}", channels.err());
    assert_eq!(relayed, Some(Route::Relay));
    assert_eq!(transport.route(), None);
}
