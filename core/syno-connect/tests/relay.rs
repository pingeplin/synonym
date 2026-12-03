//! The `syno-connect` relay scenarios of spec 2611.0008: connections through the HostApp's loopback CONNECT relay,
//! against a fake proxy and a local TLS server. Names under `.test` (RFC 6761) resolve only
//! inside the fake proxy, so a request that does not use the relay cannot reach the server.

mod support;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Value, json};
use support::fakes::{FakeProber, FakeServ, Probe, fixture, pong_for, quickconnect, refused, server_id};
use support::pki::{Leaf, TestCa};
use support::proxy::{Answer, Connect, FakeProxy};
use support::server::{Reply, TestServer, pingpong_handler};
use syno_connect::{
    Candidate, ConnectError, Connector, ConnectorConfig, Endpoint, HttpsProber, HttpsServClient, PingPong, Prober,
    RelayEndpoint, RelayPolicy, RelaySource, Route, ServClient, Target, TlsPolicy,
};

const TOKEN: [u8; 32] = [0x5a; 32];
const OTHER_TOKEN: [u8; 32] = [0x3c; 32];
/// `DE AD BE EF` eight times: a hex string no other output contains by chance.
const SEARCHABLE_TOKEN: [u8; 32] = [
    0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe,
    0xef, 0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe, 0xef, 0xde, 0xad, 0xbe, 0xef,
];
const NAS_HOST: &str = "nas.relay.test";

fn hex_of(token: &[u8; 32]) -> String {
    token.iter().map(|b| format!("{b:02x}")).collect()
}

fn bearer(token: &[u8; 32]) -> Option<String> {
    Some(format!("Bearer {}", hex_of(token)))
}

fn relay_text(port: u16, token: &[u8; 32]) -> String {
    format!(r#"{{"port": {port}, "token": "{}"}}"#, hex_of(token))
}

/// A `relay.json` in its own temporary folder. Every write sets a modification time later
/// than any before, so a rewrite is always seen.
struct RelayFile {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

static CLOCK: AtomicU64 = AtomicU64::new(1_000_000);

impl RelayFile {
    fn new() -> RelayFile {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.json");
        RelayFile { _dir: dir, path }
    }

    fn pointing_to(port: u16, token: &[u8; 32]) -> RelayFile {
        let file = RelayFile::new();
        file.write(&relay_text(port, token));
        file
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.path, text).unwrap();
        set_mtime(&self.path, UNIX_EPOCH + Duration::from_secs(CLOCK.fetch_add(10, Ordering::SeqCst)));
    }

    fn source(&self) -> Arc<RelaySource> {
        Arc::new(RelaySource::new(self.path.clone()))
    }
}

fn set_mtime(path: &Path, time: SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

fn ok_pong() -> Result<PingPong, ConnectError> {
    Ok(PingPong { success: true, ezid: String::new() })
}

async fn nas(leaf: &Leaf) -> TestServer {
    TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::json("nas-reply")).await
}

async fn tunnel_to(server: &TestServer, host: &str) -> FakeProxy {
    let proxy = FakeProxy::start(Answer::Tunnel).await;
    proxy.route(host, server.port);
    proxy
}

/// A `Direct` connector whose fake prober accepts every candidate, so `endpoint()` returns
/// `https://<host>:<port>` pinned to `pin`.
fn direct_connector(
    host: &str,
    port: u16,
    pin: [u8; 32],
    relay: Option<Arc<RelaySource>>,
    max_failures: u32,
) -> (Connector, Arc<FakeProber>) {
    let prober = FakeProber::new(|_| Probe::now(ok_pong()));
    let cfg = ConnectorConfig { relay, max_failures, ..ConnectorConfig::default() };
    let target = Target::Direct { host: host.into(), port, trusted_sha256: Some(pin) };
    let serv = FakeServ::new(|_, _, _| Err(ConnectError::Network("no Serv.php for direct targets".into())));
    (Connector::new(target, cfg, serv, prober.clone()), prober)
}

fn pinned_endpoint(server: &TestServer, host: &str, leaf: &Leaf) -> Endpoint {
    Endpoint {
        route: Route::Direct,
        base_url: server.url(host),
        tls: TlsPolicy::Pinned(vec![leaf.sha256()]),
        server_id: None,
    }
}

async fn get(client: &reqwest::Client, ep: &Endpoint) -> Result<String, reqwest::Error> {
    client.get(ep.base_url.join("/probe").unwrap()).send().await?.error_for_status()?.text().await
}

fn last_relay(prober: &FakeProber) -> Option<RelayEndpoint> {
    prober.calls().last().expect("at least one pingpong").relay.clone()
}

fn connect_to(host: &str, port: u16, token: &[u8; 32]) -> Connect {
    Connect { authority: format!("{host}:{port}"), authorization: bearer(token) }
}

async fn closed_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

// "Relay file gives port and token"

#[tokio::test]
async fn relay_file_gives_the_port_and_the_token_reaches_the_proxy() {
    let proxy = FakeProxy::start(Answer::Status(502)).await;
    let file = RelayFile::pointing_to(proxy.port, &TOKEN);

    let relay = file.source().current().expect("a valid relay file");
    let candidate = Candidate {
        route: Route::LanIp,
        base_url: url::Url::parse("https://nas.relay.test:5001").unwrap(),
        tls: TlsPolicy::SystemRoots,
    };
    let _ = HttpsProber::new(Vec::new()).pingpong(&candidate, Some(&relay)).await;

    assert_eq!(relay.port(), proxy.port);
    assert_eq!(proxy.connects(), vec![connect_to(NAS_HOST, 5001, &TOKEN)]);
}

#[test]
fn missing_relay_file_is_none() {
    let file = RelayFile::new();

    assert_eq!(file.source().current(), None);
}

// "Relay file is reread only on change"

#[test]
fn rereads_only_when_the_modification_time_or_size_changes() {
    let file = RelayFile::new();
    let a = relay_text(41001, &TOKEN);
    let b = relay_text(42002, &OTHER_TOKEN);
    let c = format!(r#"{{"port": 4303, "token": "{}"}}"#, hex_of(&TOKEN));
    assert_eq!(a.len(), b.len());
    assert_ne!(a.len(), c.len());
    file.write(&a);
    let source = file.source();
    let first = source.current();
    let stamp_a = mtime(&file.path);

    std::fs::write(&file.path, &b).unwrap();
    set_mtime(&file.path, stamp_a);
    let same_stamp = source.current();

    let stamp_b = stamp_a + Duration::from_secs(1);
    set_mtime(&file.path, stamp_b);
    let later_stamp = source.current();

    std::fs::write(&file.path, &c).unwrap();
    set_mtime(&file.path, stamp_b);
    let other_size = source.current();

    assert_eq!(first, Some(RelayEndpoint::new(41001, TOKEN)));
    assert_eq!(same_stamp, Some(RelayEndpoint::new(41001, TOKEN)));
    assert_eq!(later_stamp, Some(RelayEndpoint::new(42002, OTHER_TOKEN)));
    assert_eq!(other_size, Some(RelayEndpoint::new(4303, TOKEN)));
}

// "Malformed relay file is ignored"

#[test]
fn invalid_relay_files_are_none() {
    let hex = hex_of(&TOKEN);
    let cases = [
        "not json".to_owned(),
        format!(r#"{{"token": "{hex}"}}"#),
        format!(r#"{{"port": 0, "token": "{hex}"}}"#),
        format!(r#"{{"port": 70000, "token": "{hex}"}}"#),
        format!(r#"{{"port": 5001, "token": "{}"}}"#, &hex[..62]),
        format!(r#"{{"port": 5001, "token": "{}zz"}}"#, &hex[..62]),
        String::new(),
    ];
    for text in cases {
        let file = RelayFile::new();
        file.write(&text);

        assert_eq!(file.source().current(), None, "{text:?}");
    }
}

#[tokio::test]
async fn uppercase_token_is_valid_and_sent_in_lowercase() {
    let proxy = FakeProxy::start(Answer::Status(502)).await;
    let file = RelayFile::new();
    file.write(&format!(r#"{{"port": {}, "token": "{}"}}"#, proxy.port, hex_of(&SEARCHABLE_TOKEN).to_uppercase()));

    let relay = file.source().current().expect("an uppercase token is valid");
    let candidate = Candidate {
        route: Route::LanIp,
        base_url: url::Url::parse("https://nas.relay.test:5001").unwrap(),
        tls: TlsPolicy::SystemRoots,
    };
    let _ = HttpsProber::new(Vec::new()).pingpong(&candidate, Some(&relay)).await;

    assert_eq!(proxy.connects()[0].authorization, bearer(&SEARCHABLE_TOKEN));
}

#[test]
fn other_keys_are_ignored() {
    let file = RelayFile::new();
    file.write(&format!(r#"{{"port": 41234, "token": "{}", "v": 1}}"#, hex_of(&TOKEN)));

    assert_eq!(file.source().current().map(|r| r.port()), Some(41234));
}

// "Request goes through the relay"

#[tokio::test]
async fn request_goes_through_the_relay() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy = tunnel_to(&server, NAS_HOST).await;
    let file = RelayFile::pointing_to(proxy.port, &TOKEN);
    let (connector, _) = direct_connector(NAS_HOST, server.port, leaf.sha256(), Some(file.source()), 3);
    let ep = pinned_endpoint(&server, NAS_HOST, &leaf);

    let body = get(&connector.control_client(&ep), &ep).await;

    assert_eq!(body.unwrap(), "nas-reply");
    assert_eq!(proxy.connects(), vec![connect_to(NAS_HOST, server.port, &TOKEN)]);
}

#[tokio::test]
async fn without_the_relay_the_test_name_does_not_resolve() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy = tunnel_to(&server, NAS_HOST).await;
    let _file = RelayFile::pointing_to(proxy.port, &TOKEN);
    let (connector, _) = direct_connector(NAS_HOST, server.port, leaf.sha256(), None, 3);
    let ep = pinned_endpoint(&server, NAS_HOST, &leaf);

    let body = get(&connector.control_client(&ep), &ep).await;

    assert!(body.is_err());
    assert_eq!(proxy.accepted(), 0);
    assert_eq!(server.accepted(), 0);
}

// "Pinning holds through the proxy"

#[tokio::test]
async fn pinning_and_certificate_errors_are_unchanged_through_the_relay() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;
    let proxy = tunnel_to(&server, NAS_HOST).await;
    let relay = proxy.endpoint(TOKEN);
    let prober = HttpsProber::new(Vec::new());
    let candidate = |tls| Candidate { route: Route::Direct, base_url: server.url(NAS_HOST), tls };
    let other = [7u8; 32];

    let pinned = prober.pingpong(&candidate(TlsPolicy::SystemRootsThenPinned(vec![leaf.sha256()])), Some(&relay)).await;
    let after_pinned = proxy.connects().len();
    let changed = prober.pingpong(&candidate(TlsPolicy::SystemRootsThenPinned(vec![other])), Some(&relay)).await;
    let after_changed = proxy.connects().len();
    let untrusted = prober.pingpong(&candidate(TlsPolicy::SystemRoots), Some(&relay)).await;
    let after_untrusted = proxy.connects().len();

    assert_eq!(pinned, Ok(PingPong { success: true, ezid: String::new() }));
    assert_eq!(changed, Err(ConnectError::CertificateChanged { expected: other, actual: leaf.sha256() }));
    assert_eq!(untrusted, Err(ConnectError::CertificateUntrusted { sha256: leaf.sha256() }));
    assert_eq!((after_pinned, after_changed, after_untrusted), (1, 2, 3));
}

#[tokio::test]
async fn wrong_pin_through_the_relay_sends_no_request() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy = tunnel_to(&server, NAS_HOST).await;
    let file = RelayFile::pointing_to(proxy.port, &TOKEN);
    let (connector, _) = direct_connector(NAS_HOST, server.port, leaf.sha256(), Some(file.source()), 3);
    let ep = Endpoint { tls: TlsPolicy::Pinned(vec![[7; 32]]), ..pinned_endpoint(&server, NAS_HOST, &leaf) };

    let body = get(&connector.control_client(&ep), &ep).await;

    assert!(body.is_err());
    assert_eq!(proxy.connects().len(), 1);
    assert!(server.accepted() > 0, "the tunnel must have reached the server");
    assert!(server.requests().is_empty());
}

// "Resolution passes the relay to every call"

#[tokio::test]
async fn resolution_passes_the_relay_to_every_probe_and_serv_request() {
    let info = fixture("server_info_dev");
    let id = server_id(&info);
    let file = RelayFile::pointing_to(45678, &TOKEN);
    let serv = FakeServ::info(info);
    let prober = FakeProber::new(move |_| Probe::now(pong_for(&id)));
    let cfg = ConnectorConfig { relay: Some(file.source()), ..ConnectorConfig::default() };
    let connector = Connector::new(quickconnect("qc"), cfg, serv.clone(), prober.clone());

    connector.endpoint().await.unwrap();

    let ports: Vec<_> = serv
        .calls()
        .iter()
        .map(|c| c.relay.as_ref().map(RelayEndpoint::port))
        .chain(prober.calls().iter().map(|c| c.relay.as_ref().map(RelayEndpoint::port)))
        .collect();
    assert!(!serv.calls().is_empty() && !prober.calls().is_empty());
    assert!(ports.iter().all(|p| *p == Some(45678)), "{ports:?}");
}

#[tokio::test]
async fn without_a_relay_source_nothing_uses_a_relay() {
    let info = fixture("server_info_dev");
    let id = server_id(&info);
    let _file = RelayFile::pointing_to(45678, &TOKEN);
    let serv = FakeServ::info(info);
    let prober = FakeProber::new(move |_| Probe::now(pong_for(&id)));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), serv.clone(), prober.clone());

    connector.endpoint().await.unwrap();

    assert!(!serv.calls().is_empty() && !prober.calls().is_empty());
    assert!(serv.calls().iter().all(|c| c.relay.is_none()));
    assert!(prober.calls().iter().all(|c| c.relay.is_none()));
}

// "Relay change triggers a new resolution"

#[tokio::test]
async fn a_new_relay_file_resolves_again_and_builds_new_clients() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy_a = tunnel_to(&server, NAS_HOST).await;
    let proxy_b = tunnel_to(&server, NAS_HOST).await;
    let file = RelayFile::pointing_to(proxy_a.port, &TOKEN);
    let (connector, prober) = direct_connector(NAS_HOST, server.port, leaf.sha256(), Some(file.source()), 3);
    let ep = connector.endpoint().await.unwrap();
    get(&connector.control_client(&ep), &ep).await.unwrap();
    let probes_before = prober.calls().len();
    let accepted_a = proxy_a.accepted();
    assert!(prober.calls().iter().all(|c| c.relay.as_ref().map(RelayEndpoint::port) == Some(proxy_a.port)));

    file.write(&relay_text(proxy_b.port, &OTHER_TOKEN));
    let ep = connector.endpoint().await.unwrap();
    let body = get(&connector.control_client(&ep), &ep).await;

    assert_eq!(body.unwrap(), "nas-reply");
    let calls = prober.calls();
    assert!(calls.len() > probes_before);
    assert!(calls[probes_before..].iter().all(|c| c.relay == Some(proxy_b.endpoint(OTHER_TOKEN))));
    assert_eq!(proxy_b.connects(), vec![connect_to(NAS_HOST, server.port, &OTHER_TOKEN)]);
    assert_eq!(proxy_a.accepted(), accepted_a);
}

// "Deleted relay file returns to direct"

#[tokio::test]
async fn deleted_relay_file_connects_directly_without_a_failure() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy = FakeProxy::start(Answer::Tunnel).await;
    let file = RelayFile::pointing_to(proxy.port, &TOKEN);
    let (connector, prober) = direct_connector("127.0.0.1", server.port, leaf.sha256(), Some(file.source()), 3);
    let ep = connector.endpoint().await.unwrap();
    get(&connector.control_client(&ep), &ep).await.unwrap();
    let through_relay = proxy.connects();
    let probes_before = prober.calls().len();
    let accepted_before = proxy.accepted();

    std::fs::remove_file(&file.path).unwrap();
    let ep = connector.endpoint().await.unwrap();
    let body = get(&connector.control_client(&ep), &ep).await;

    assert_eq!(through_relay, vec![connect_to("127.0.0.1", server.port, &TOKEN)]);
    assert!(prober.calls().len() > probes_before, "the endpoint must be resolved again");
    assert_eq!(last_relay(&prober), None);
    assert_eq!(body.unwrap(), "nas-reply");
    assert_eq!(proxy.accepted(), accepted_before);
}

// "Dead relay falls back after one failure"

#[tokio::test]
async fn refused_relay_is_dropped_after_one_control_failure() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy_a = FakeProxy::start(Answer::Tunnel).await;
    let port_a = proxy_a.port;
    let file = RelayFile::pointing_to(port_a, &TOKEN);
    let source = file.source();
    let (connector, prober) = direct_connector("127.0.0.1", server.port, leaf.sha256(), Some(source.clone()), 3);
    let ep = connector.endpoint().await.unwrap();
    assert_eq!(last_relay(&prober).map(|r| r.port()), Some(port_a));

    proxy_a.close().await;
    let failed = get(&connector.control_client(&ep), &ep).await;
    connector.report_failure();
    let probes_before = prober.calls().len();
    let ep = connector.endpoint().await.unwrap();
    let direct = get(&connector.control_client(&ep), &ep).await;

    assert!(failed.is_err());
    assert!(prober.calls().len() > probes_before, "the endpoint must be resolved again");
    assert_eq!(last_relay(&prober), None);
    assert_eq!(direct.unwrap(), "nas-reply");

    file.write(&relay_text(port_a, &TOKEN));
    assert_eq!(source.current(), None, "the same content stays dead");

    let proxy_b = FakeProxy::start(Answer::Tunnel).await;
    file.write(&relay_text(proxy_b.port, &OTHER_TOKEN));
    let probes_before = prober.calls().len();
    connector.endpoint().await.unwrap();

    assert!(prober.calls().len() > probes_before);
    assert_eq!(last_relay(&prober), Some(proxy_b.endpoint(OTHER_TOKEN)));
}

// "Relay already dead at resolution"

#[tokio::test]
async fn resolution_through_a_dead_relay_fails_once_then_connects_directly() {
    let file = RelayFile::pointing_to(closed_port().await, &TOKEN);
    let prober = Arc::new(RelayAware::default());
    let cfg = ConnectorConfig { relay: Some(file.source()), ..ConnectorConfig::default() };
    let serv = FakeServ::new(|_, _, _| unreachable!());
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let connector = Connector::new(target, cfg, serv, prober.clone());

    let first = connector.endpoint().await;
    let second = connector.endpoint().await;

    assert!(first.is_err());
    assert_eq!(second.map(|ep| ep.route), Ok(Route::Direct));
    assert_eq!(prober.relays(), vec![true, false]);
}

/// Fails with a text that names neither "refused" nor "connect" whenever a relay is given;
/// records whether each call had one.
#[derive(Default)]
struct RelayAware(std::sync::Mutex<Vec<bool>>);

impl RelayAware {
    fn relays(&self) -> Vec<bool> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait]
impl Prober for RelayAware {
    async fn pingpong(&self, _: &Candidate, relay: Option<&RelayEndpoint>) -> Result<PingPong, ConnectError> {
        self.0.lock().unwrap().push(relay.is_some());
        match relay {
            Some(_) => Err(ConnectError::Network("x".into())),
            None => ok_pong(),
        }
    }
}

// "Live relay refusals do not mark it dead"

#[tokio::test]
async fn a_relay_that_answers_is_not_dead() {
    for status in [403, 407, 502] {
        let leaf = Leaf::self_signed(&[NAS_HOST]);
        let server = nas(&leaf).await;
        let proxy = FakeProxy::start(Answer::Status(status)).await;
        let file = RelayFile::pointing_to(proxy.port, &TOKEN);
        let (connector, prober) = direct_connector(NAS_HOST, server.port, leaf.sha256(), Some(file.source()), 3);
        let ep = connector.endpoint().await.unwrap();
        let probes_after_resolution = prober.calls().len();

        let first = get(&connector.control_client(&ep), &ep).await;
        connector.report_failure();
        let still_cached = connector.endpoint().await.unwrap();
        let _ = get(&connector.control_client(&still_cached), &still_cached).await;

        assert!(first.is_err(), "{status}");
        assert_eq!(prober.calls().len(), probes_after_resolution, "{status}: one failure keeps the endpoint");
        assert_eq!(proxy.connects().len(), 2, "{status}: the next request still goes through the relay");
        assert!(connector.uses_relay(), "{status}");

        connector.report_failure();
        connector.report_failure();
        connector.endpoint().await.unwrap();

        assert!(prober.calls().len() > probes_after_resolution, "{status}: three failures drop the endpoint");
        assert_eq!(last_relay(&prober).map(|r| r.port()), Some(proxy.port), "{status}");
    }
}

/// A loopback port whose listen queue is full: a new connection is neither accepted nor
/// refused, so the connector's port check times out. Keep the listener and the held
/// connections alive for the test.
async fn unanswered_port() -> (tokio::net::TcpListener, Vec<std::net::TcpStream>, u16) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let address = listener.local_addr().unwrap();
    let mut held = Vec::new();
    loop {
        match std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)) {
            Ok(stream) => held.push(stream),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => break,
            Err(e) => panic!("cannot fill the listen queue: {e}"),
        }
        assert!(held.len() < 300, "the listen queue never filled");
    }
    (listener, held, address.port())
}

#[tokio::test]
async fn a_relay_port_check_that_times_out_does_not_mark_it_dead() {
    let (_listener, _held, port) = unanswered_port().await;
    let file = RelayFile::pointing_to(port, &TOKEN);
    let source = file.source();
    let (connector, prober) = direct_connector(NAS_HOST, 5001, [1; 32], Some(source.clone()), 3);
    connector.endpoint().await.unwrap();
    let probes = prober.calls().len();

    let started = std::time::Instant::now();
    connector.report_failure();
    let checked_for = started.elapsed();
    connector.endpoint().await.unwrap();

    assert!(
        checked_for >= Duration::from_millis(900),
        "the port check must have waited for its timeout: {checked_for:?}"
    );
    assert_eq!(source.current().map(|r| r.port()), Some(port));
    assert!(connector.uses_relay());
    assert_eq!(prober.calls().len(), probes, "one failure keeps the endpoint");
}

#[tokio::test]
async fn a_resolution_failure_with_a_timed_out_port_check_keeps_the_relay() {
    let (_listener, _held, port) = unanswered_port().await;
    let file = RelayFile::pointing_to(port, &TOKEN);
    let prober = Arc::new(RelayAware::default());
    let cfg = ConnectorConfig { relay: Some(file.source()), ..ConnectorConfig::default() };
    let serv = FakeServ::new(|_, _, _| unreachable!());
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let connector = Connector::new(target, cfg, serv, prober.clone());

    let first = connector.endpoint().await;
    let second = connector.endpoint().await;

    assert!(first.is_err() && second.is_err());
    assert_eq!(prober.relays(), vec![true, true]);
    assert!(connector.uses_relay());
}

// "Endpoint and relay share one pool"

#[tokio::test]
async fn one_endpoint_and_relay_share_a_connection_per_channel() {
    let leaf = Leaf::self_signed(&[NAS_HOST]);
    let server = nas(&leaf).await;
    let proxy = tunnel_to(&server, NAS_HOST).await;
    let file = RelayFile::pointing_to(proxy.port, &TOKEN);
    let (connector, _) = direct_connector(NAS_HOST, server.port, leaf.sha256(), Some(file.source()), 3);
    let ep = pinned_endpoint(&server, NAS_HOST, &leaf);

    get(&connector.control_client(&ep), &ep).await.unwrap();
    get(&connector.control_client(&ep), &ep).await.unwrap();
    let after_control = proxy.accepted();
    get(&connector.transfer_client(&ep), &ep).await.unwrap();

    assert_eq!(after_control, 1);
    assert_eq!(proxy.accepted(), 2);
    assert_eq!(server.requests().len(), 3);
}

// "Serv client works with and without relay"

#[tokio::test]
async fn serv_php_goes_through_the_relay_and_the_client_is_not_fixed() {
    let ca = TestCa::new();
    let leaf = ca.issue(&["serv.relay.test", "127.0.0.1"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| {
        Reply::json(r#"{"errno":0,"via":"serv"}"#)
    })
    .await;
    let proxy = tunnel_to(&server, "serv.relay.test").await;
    let client = HttpsServClient::new(vec![ca.der()]);

    let relayed =
        client.post(&format!("serv.relay.test:{}", server.port), json!({}), Some(&proxy.endpoint(TOKEN))).await;
    let accepted_after_relay = proxy.accepted();
    let direct = client.post(&format!("127.0.0.1:{}", server.port), json!({}), None).await;

    assert_eq!(relayed.unwrap(), json!({"errno": 0, "via": "serv"}));
    assert_eq!(proxy.connects(), vec![connect_to("serv.relay.test", server.port, &TOKEN)]);
    assert_eq!(direct.unwrap(), json!({"errno": 0, "via": "serv"}));
    assert_eq!(proxy.accepted(), accepted_after_relay);
}

// "Allow list holds QuickConnect candidates", "Direct target needs no Serv lookup", "Unresolved QuickConnect target resolves once", "Ask policy still records candidates"

fn targets(list: &[(&str, u16)]) -> HashSet<(String, u16)> {
    list.iter().map(|(h, p)| (h.to_string(), *p)).collect()
}

/// Every candidate of `server_info_full`, written out by hand.
fn full_targets() -> HashSet<(String, u16)> {
    targets(&[
        ("10-1-0-11.fullnas.direct.quickconnect.to", 5443),
        ("10-1-0-12.fullnas.direct.quickconnect.to", 5443),
        ("10.1.0.11", 5443),
        ("10.1.0.12", 5443),
        ("nas.ddns.example", 5443),
        ("nas.fqdn.example", 5443),
        ("syn4-wan.fullnas.direct.quickconnect.to", 5443),
        ("syn4-wan.fullnas.direct.quickconnect.to", 15443),
        ("203.0.113.20", 5443),
        ("203.0.113.20", 15443),
        ("relay.example", 40443),
    ])
}

fn set(list: Vec<(String, u16)>) -> HashSet<(String, u16)> {
    list.into_iter().collect()
}

fn only_relay_answers(server_id: String) -> Arc<FakeProber> {
    FakeProber::new(move |c| match c.route {
        Route::Relay => Probe::now(pong_for(&server_id)),
        _ => Probe::now(refused()),
    })
}

#[tokio::test]
async fn targets_are_every_candidate_of_the_reply() {
    let info = fixture("server_info_full");
    let prober = only_relay_answers(server_id(&info));
    let cfg = ConnectorConfig { relay_policy: RelayPolicy::Allow, ..ConnectorConfig::default() };
    let connector = Connector::new(quickconnect("qc"), cfg, FakeServ::info(info), prober);

    connector.endpoint().await.unwrap();
    let found = connector.relay_targets().await;

    assert_eq!(set(found), full_targets());
}

#[tokio::test]
async fn targets_include_the_relay_of_request_tunnel() {
    let info = fixture("server_info_dev");
    let tunnel = fixture("request_tunnel_dev");
    let serv = FakeServ::new(move |_, _, body| match body["command"].as_str() {
        Some("get_server_info") => Ok(info.clone()),
        Some("request_tunnel") => Ok(tunnel.clone()),
        _ => Err(ConnectError::Network("unexpected command".into())),
    });
    let prober = only_relay_answers(server_id(&fixture("server_info_dev")));
    let cfg = ConnectorConfig { relay_policy: RelayPolicy::Allow, ..ConnectorConfig::default() };
    let connector = Connector::new(quickconnect("qc"), cfg, serv, prober);

    connector.endpoint().await.unwrap();
    let found = set(connector.relay_targets().await);

    assert!(found.contains(&("mynas.tw3.quickconnect.to".to_owned(), 443)), "{found:?}");
    assert!(found.contains(&("10.0.0.10".to_owned(), 5443)), "{found:?}");
}

#[tokio::test]
async fn direct_target_needs_no_network() {
    let serv = FakeServ::new(|_, _, _| unreachable!());
    let prober = FakeProber::new(|_| Probe::now(ok_pong()));
    let target = Target::Direct { host: "nas.example".into(), port: 5001, trusted_sha256: None };
    let connector = Connector::new(target, ConnectorConfig::default(), serv.clone(), prober.clone());

    let found = connector.relay_targets().await;

    assert_eq!(found, vec![("nas.example".to_owned(), 5001)]);
    assert_eq!((serv.calls().len(), prober.calls().len()), (0, 0));
}

#[tokio::test]
async fn unresolved_quickconnect_resolves_once_for_concurrent_calls() {
    let info = fixture("server_info_full");
    let serv = FakeServ::info(info);
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), serv.clone(), prober);

    let (first, second) = tokio::join!(connector.relay_targets(), connector.relay_targets());

    assert_eq!(serv.count("get_server_info"), 1);
    assert_eq!(set(first), full_targets());
    assert_eq!(set(second), full_targets());
}

#[tokio::test]
async fn serv_failure_gives_an_empty_list_and_is_not_recorded() {
    let serv = FakeServ::new(|_, _, _| Err(ConnectError::Network("down".into())));
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), serv.clone(), prober);

    let first = connector.relay_targets().await;
    let sent_after_first = serv.count("get_server_info");
    let second = connector.relay_targets().await;

    assert!(first.is_empty() && second.is_empty());
    assert_eq!(sent_after_first, 1);
    assert_eq!(serv.count("get_server_info"), 2);
}

/// Never answers.
struct StalledServ;

#[async_trait]
impl ServClient for StalledServ {
    async fn post(&self, _: &str, _: Value, _: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn silent_serv_gives_up_after_ten_seconds() {
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), Arc::new(StalledServ), prober);
    let started = tokio::time::Instant::now();

    let found = connector.relay_targets().await;

    assert!(found.is_empty());
    assert_eq!(started.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn returns_when_get_server_info_answers_without_waiting_for_probes() {
    let info = fixture("server_info_full");
    let prober = FakeProber::new(|_| Probe::After(Duration::from_secs(30), refused()));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), FakeServ::info(info), prober);
    let started = tokio::time::Instant::now();

    let found = connector.relay_targets().await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(set(found), full_targets());
}

#[tokio::test]
async fn ask_still_records_the_candidates() {
    let info = fixture("server_info_full");
    let serv = FakeServ::info(info);
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = Connector::new(quickconnect("qc"), ConnectorConfig::default(), serv.clone(), prober);

    let result = connector.endpoint().await;
    let found = connector.relay_targets().await;

    assert!(matches!(result, Err(ConnectError::RelayConsentRequired { .. })), "{result:?}");
    assert_eq!(set(found), full_targets());
    assert_eq!(serv.count("request_tunnel"), 0);
}

// "Token never appears in output", "Proxy 407 is a network error"

#[tokio::test]
async fn token_never_appears_in_output_and_407_is_a_network_error() {
    let hex = hex_of(&SEARCHABLE_TOKEN);
    let proxy = FakeProxy::start(Answer::Status(407)).await;
    let file = RelayFile::pointing_to(proxy.port, &SEARCHABLE_TOKEN);
    let source = file.source();
    let relay = source.current().unwrap();
    let cfg = ConnectorConfig { relay: Some(source.clone()), ..ConnectorConfig::default() };
    let candidate = Candidate {
        route: Route::Direct,
        base_url: url::Url::parse("https://nas.relay.test:5001").unwrap(),
        tls: TlsPolicy::SystemRoots,
    };

    let error = HttpsProber::new(Vec::new()).pingpong(&candidate, Some(&relay)).await.unwrap_err();

    assert!(matches!(error, ConnectError::Network(_)), "{error:?}");
    assert_eq!(proxy.connects()[0].authorization, bearer(&SEARCHABLE_TOKEN), "the request must have carried the token");
    assert_eq!(format!("{relay:?}"), format!(r#"RelayEndpoint {{ port: {}, token: "[REDACTED]" }}"#, proxy.port));
    assert_eq!(format!("{source:?}"), "RelaySource { .. }");
    let outputs = [format!("{cfg:?}"), format!("{error}"), format!("{error:?}")];
    for output in outputs {
        assert_no_token(&output, &hex);
    }
}

/// No form of the token: hex in either case, or its bytes as decimals (`[222, 173, …]`),
/// as `0xde`, or as text.
fn assert_no_token(output: &str, hex: &str) {
    let lower = output.to_lowercase();
    assert!(!lower.contains(&hex.to_lowercase()) && !lower.contains("deadbeef"), "{output}");
    assert!(
        !output.contains("222") && !output.contains("173") && !output.contains("190") && !output.contains("239"),
        "{output}"
    );
    assert!(!lower.contains("0xde") && !lower.contains("0xad") && !lower.contains("token:"), "{output}");
}
