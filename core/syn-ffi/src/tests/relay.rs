//! "Relay file reaches the Connector", "Transport reports whether it uses relay", "Direct core returns its own target", "Constructor does not read the relay file", "Relay target debug hides the host" of spec 2611.0008: the relay file reaches the `Connector` only through `relay_file`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use syno_connect::{Candidate, ConnectError, PingPong, Prober, RelayEndpoint, RelayPolicy, ServClient, Target};
use syno_drive::Transport;

use crate::{ConnectTarget, ConnectorTransport, CoreConfig, RelayChoice, RelayTarget, SynCore};

/// Answers every pingpong and records the relay port it was given.
#[derive(Default)]
struct RecordingProber(Mutex<Vec<Option<u16>>>);

impl RecordingProber {
    fn relays(&self) -> Vec<Option<u16>> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait]
impl Prober for RecordingProber {
    async fn pingpong(&self, _: &Candidate, relay: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        self.0.lock().unwrap().push(relay.map(RelayEndpoint::port));
        Ok(PingPong { success: true, ezid: String::new() })
    }
}

#[derive(Default)]
struct CountingServ(Mutex<usize>);

#[async_trait]
impl ServClient for CountingServ {
    async fn post(&self, _: &str, _: Value, _: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        *self.0.lock().unwrap() += 1;
        Err(ConnectError::Network("no Serv.php in this test".into()))
    }
}

fn direct() -> Target {
    Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None }
}

fn write_relay(dir: &Path, port: u16) -> PathBuf {
    let path = dir.join("relay.json");
    std::fs::write(&path, format!(r#"{{"port": {port}, "token": "{}"}}"#, "ab".repeat(32))).unwrap();
    path
}

fn transport(relay_file: Option<PathBuf>, prober: Arc<RecordingProber>) -> ConnectorTransport {
    ConnectorTransport::with_clients(direct(), RelayPolicy::Ask, relay_file, Arc::new(CountingServ::default()), prober)
}

fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[tokio::test]
async fn relay_file_reaches_the_connector() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_relay(dir.path(), 47001);
    let prober = Arc::new(RecordingProber::default());

    transport(Some(path), prober.clone()).current().await.unwrap();

    assert_eq!(prober.relays(), vec![Some(47001)]);
}

#[tokio::test]
async fn without_relay_file_the_relay_is_never_used() {
    let dir = tempfile::tempdir().unwrap();
    let _path = write_relay(dir.path(), 47001);
    let prober = Arc::new(RecordingProber::default());

    transport(None, prober.clone()).current().await.unwrap();

    assert_eq!(prober.relays(), vec![None]);
}

#[test]
fn uses_relay_follows_the_relay_file_before_any_connection() {
    let dir = tempfile::tempdir().unwrap();
    let valid = write_relay(dir.path(), 47001);
    let invalid = dir.path().join("invalid.json");
    std::fs::write(&invalid, "{\"port\": 0}").unwrap();
    let missing = dir.path().join("missing.json");
    let prober = Arc::new(RecordingProber::default());

    assert!(transport(Some(valid.clone()), prober.clone()).uses_relay());
    assert!(!transport(None, prober.clone()).uses_relay());
    assert!(!transport(Some(missing), prober.clone()).uses_relay());
    assert!(!transport(Some(invalid), prober.clone()).uses_relay());
    assert!(prober.relays().is_empty());
}

#[tokio::test]
async fn uses_relay_is_false_once_the_relay_is_dead() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_relay(dir.path(), closed_port());
    let transport = transport(Some(path), Arc::new(RecordingProber::default()));
    transport.current().await.unwrap();
    let before = transport.uses_relay();

    transport.report_failure();

    assert!(before);
    assert!(!transport.uses_relay());
}

fn config(dir: &tempfile::TempDir, relay_file: Option<String>) -> CoreConfig {
    CoreConfig {
        target: ConnectTarget::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None },
        account: "tester".into(),
        store_path: dir.path().join("store/sync.sqlite").to_string_lossy().into_owned(),
        relay_policy: RelayChoice::Ask,
        page_size: 500,
        relay_file,
    }
}

#[tokio::test]
async fn direct_relay_targets_are_the_target_itself() {
    let dir = tempfile::tempdir().unwrap();
    let core = SynCore::new(config(&dir, None), None).unwrap();

    let targets = core.relay_targets().await;

    assert_eq!(targets, vec![RelayTarget { host: "nas.example".into(), port: 5001 }]);
}

#[tokio::test]
async fn direct_relay_targets_need_no_network() {
    let serv = Arc::new(CountingServ::default());
    let prober = Arc::new(RecordingProber::default());
    let transport = ConnectorTransport::with_clients(direct(), RelayPolicy::Ask, None, serv.clone(), prober.clone());

    let targets = transport.relay_targets().await;

    assert_eq!(targets, vec![("nas.example".to_owned(), 5001)]);
    assert_eq!(*serv.0.lock().unwrap(), 0);
    assert!(prober.relays().is_empty());
}

#[test]
fn constructor_does_not_read_the_relay_file() {
    let dir = tempfile::tempdir().unwrap();
    let unreachable = dir.path().join("no-such-folder/relay.json").to_string_lossy().into_owned();
    assert!(tokio::runtime::Handle::try_current().is_err());

    let core = SynCore::new(config(&dir, Some(unreachable)), None);

    assert!(core.is_ok());
}

#[test]
fn relay_target_debug_hides_the_host() {
    let target = RelayTarget { host: "10.11.12.13".into(), port: 5001 };

    let text = format!("{target:?}");

    assert!(!text.contains("10.11.12.13"), "{text}");
    assert!(text.contains("5001"), "{text}");
}
