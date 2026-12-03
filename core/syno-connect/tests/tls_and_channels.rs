//! "TLS rules never fall back to trust-all" and "Two channels keep their own timeouts",
//! against a local TLS server in real time.

mod support;

use std::time::{Duration, Instant};

use support::fakes::{FakeProber, FakeServ, Probe, refused};
use support::pki::{Leaf, TestCa, sha256};
use support::server::{Body, Reply, TestServer, server_config_with_foreign_key};
use syno_connect::{Connector, ConnectorConfig, Endpoint, Route, Target, TlsPolicy};

const SHORT: Duration = Duration::from_millis(300);

/// "TLS rules never fall back to trust-all" checks TLS decisions only, so it keeps the default timeouts.
fn tls_connector(extra_roots: &[Vec<u8>]) -> Connector {
    connector_with(ConnectorConfig { extra_roots: extra_roots.to_vec(), ..ConnectorConfig::default() })
}

/// "Two channels keep their own timeouts" checks timeouts, so it uses short ones in real time.
fn connector() -> Connector {
    connector_with(ConnectorConfig { control_timeout: SHORT, transfer_read_idle_timeout: SHORT, ..ConnectorConfig::default() })
}

fn connector_with(cfg: ConnectorConfig) -> Connector {
    let target = Target::Direct { host: "127.0.0.1".into(), port: 1, trusted_sha256: None };
    Connector::new(target, cfg, FakeServ::new(|_, _, _| unreachable!()), FakeProber::new(|_| Probe::now(refused())))
}

fn endpoint(server: &TestServer, tls: TlsPolicy) -> Endpoint {
    endpoint_at(server, "127.0.0.1", tls)
}

fn endpoint_at(server: &TestServer, host: &str, tls: TlsPolicy) -> Endpoint {
    Endpoint { route: Route::Direct, base_url: server.url(host), tls, server_id: None }
}

/// How a client reaches the server: the URL host and the extra trusted roots.
struct Trust<'a> {
    host: &'a str,
    extra_roots: &'a [Vec<u8>],
}

const NO_EXTRA_TRUST: Trust<'static> = Trust { host: "127.0.0.1", extra_roots: &[] };

#[derive(Debug, Clone, Copy)]
enum Channel {
    Control,
    Transfer,
}

const CHANNELS: [Channel; 2] = [Channel::Control, Channel::Transfer];

fn client(connector: &Connector, channel: Channel, ep: &Endpoint) -> reqwest::Client {
    match channel {
        Channel::Control => connector.control_client(ep),
        Channel::Transfer => connector.transfer_client(ep),
    }
}

async fn get(client: &reqwest::Client, ep: &Endpoint) -> Result<String, reqwest::Error> {
    client.get(ep.base_url.join("/probe").unwrap()).send().await?.text().await
}

async fn self_signed_server() -> (TestServer, Leaf) {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::json("ok")).await;
    (server, leaf)
}

async fn assert_accepted(tls: TlsPolicy, server: &TestServer) {
    assert_accepted_with(&NO_EXTRA_TRUST, tls, server).await;
}

async fn assert_accepted_with(trust: &Trust<'_>, tls: TlsPolicy, server: &TestServer) {
    for channel in CHANNELS {
        let connector = tls_connector(trust.extra_roots);
        let ep = endpoint_at(server, trust.host, tls.clone());
        let body = get(&client(&connector, channel, &ep), &ep).await;
        assert_eq!(body.as_deref().ok(), Some("ok"), "{channel:?} with {tls:?}: {body:?}");
    }
}

async fn assert_rejected(tls: TlsPolicy, server: &TestServer) {
    assert_rejected_with(&NO_EXTRA_TRUST, tls, server).await;
}

async fn assert_rejected_with(trust: &Trust<'_>, tls: TlsPolicy, server: &TestServer) {
    let requests_before = server.requests().len();
    for channel in CHANNELS {
        let connector = tls_connector(trust.extra_roots);
        let ep = endpoint_at(server, trust.host, tls.clone());
        let result = get(&client(&connector, channel, &ep), &ep).await;
        assert!(result.is_err(), "{channel:?} with {tls:?} must fail");
    }
    assert!(server.accepted() > 0, "the TCP connection must have reached the server");
    assert_eq!(server.requests().len(), requests_before, "no HTTP request may pass a rejected handshake");
}

#[tokio::test]
async fn pinned_leaf_fingerprint_is_accepted() {
    let (server, leaf) = self_signed_server().await;
    assert_accepted(TlsPolicy::Pinned(vec![leaf.sha256()]), &server).await;
}

#[tokio::test]
async fn pinned_other_fingerprint_is_rejected() {
    let (server, _) = self_signed_server().await;
    assert_rejected(TlsPolicy::Pinned(vec![[7; 32]]), &server).await;
}

#[tokio::test]
async fn empty_pin_list_rejects_every_certificate() {
    let (server, _) = self_signed_server().await;
    assert_rejected(TlsPolicy::Pinned(vec![]), &server).await;
}

#[tokio::test]
async fn system_roots_reject_a_self_signed_certificate() {
    let (server, _) = self_signed_server().await;
    assert_rejected(TlsPolicy::SystemRoots, &server).await;
}

#[tokio::test]
async fn system_roots_then_pinned_falls_back_to_the_pin() {
    let (server, leaf) = self_signed_server().await;
    assert_accepted(TlsPolicy::SystemRootsThenPinned(vec![[7; 32], leaf.sha256()]), &server).await;
}

#[tokio::test]
async fn system_roots_then_pinned_rejects_another_pin() {
    let (server, _) = self_signed_server().await;
    assert_rejected(TlsPolicy::SystemRootsThenPinned(vec![[7; 32]]), &server).await;
}

#[tokio::test]
async fn pinned_certificate_appended_to_a_foreign_chain_is_rejected() {
    let pinned = Leaf::self_signed(&["nas.invalid"]);
    let attacker = Leaf::self_signed(&["attacker.invalid"]);
    let chain = vec![attacker.cert.clone(), pinned.cert.clone()];
    let server = TestServer::with_cert(chain, attacker.clone_key(), |_| Reply::json("ok")).await;

    assert_rejected(TlsPolicy::Pinned(vec![sha256(&pinned.cert)]), &server).await;
}

#[tokio::test]
async fn pinned_ignores_system_trust_of_the_certificate() {
    let ca = TestCa::new();
    let leaf = ca.issue(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::json("ok")).await;
    let trusted = Trust { host: "localhost", extra_roots: &[ca.der()] };

    assert_accepted_with(&trusted, TlsPolicy::SystemRoots, &server).await;
    assert_rejected_with(&trusted, TlsPolicy::Pinned(vec![[7; 32]]), &server).await;
}

async fn assert_foreign_key_rejected(versions: &[&'static rustls::SupportedProtocolVersion]) {
    let pinned = Leaf::self_signed(&["nas.invalid"]);
    let other = Leaf::self_signed(&["other.invalid"]);
    let config = server_config_with_foreign_key(pinned.cert.clone(), other.clone_key(), versions);
    let server = TestServer::start(config, |_| Reply::json("ok")).await;

    assert_rejected(TlsPolicy::Pinned(vec![pinned.sha256()]), &server).await;
}

#[tokio::test]
async fn pinned_certificate_without_its_private_key_is_rejected_on_tls13() {
    assert_foreign_key_rejected(&[&rustls::version::TLS13]).await;
}

#[tokio::test]
async fn pinned_certificate_without_its_private_key_is_rejected_on_tls12() {
    assert_foreign_key_rejected(&[&rustls::version::TLS12]).await;
}

#[tokio::test]
async fn control_and_transfer_use_separate_connections() {
    let (server, leaf) = self_signed_server().await;
    let connector = connector();
    let ep = endpoint(&server, TlsPolicy::Pinned(vec![leaf.sha256()]));

    get(&connector.control_client(&ep), &ep).await.unwrap();
    get(&connector.transfer_client(&ep), &ep).await.unwrap();

    assert_eq!(server.accepted(), 2);
}

#[tokio::test]
async fn control_clients_for_one_endpoint_share_a_connection() {
    let (server, leaf) = self_signed_server().await;
    let connector = connector();
    let ep = endpoint(&server, TlsPolicy::Pinned(vec![leaf.sha256()]));

    get(&connector.control_client(&ep), &ep).await.unwrap();
    get(&connector.control_client(&ep), &ep).await.unwrap();

    assert_eq!(server.requests().len(), 2);
    assert_eq!(server.accepted(), 1);
}

#[tokio::test]
async fn transfer_fails_when_the_body_stalls() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::body(200, Body::StallAfterHeaders(100)))
    .await;
    let connector = connector();
    let ep = endpoint(&server, TlsPolicy::Pinned(vec![leaf.sha256()]));

    let started = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(5), get(&connector.transfer_client(&ep), &ep)).await;
    let elapsed = started.elapsed();

    let Ok(result) = result else { panic!("a stalled transfer must fail by itself") };
    assert!(result.is_err());
    assert!(elapsed >= Duration::from_millis(250) && elapsed < Duration::from_millis(1500), "{elapsed:?}");
}

#[tokio::test]
async fn transfer_succeeds_while_data_keeps_arriving() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| {
        Reply::body(200, Body::Drip { len: 30, interval: Duration::from_millis(100) })
    })
    .await;
    let connector = connector();
    let ep = endpoint(&server, TlsPolicy::Pinned(vec![leaf.sha256()]));

    let started = Instant::now();
    let body = get(&connector.transfer_client(&ep), &ep).await.unwrap();

    assert_eq!(body.len(), 30);
    assert!(started.elapsed() > SHORT * 2, "the download must outlast both short timeouts");
}

#[tokio::test]
async fn control_request_fails_at_the_total_timeout() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server =
        TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::json("late").delayed(SHORT * 2)).await;
    let connector = connector();
    let ep = endpoint(&server, TlsPolicy::Pinned(vec![leaf.sha256()]));

    let started = Instant::now();
    let result = get(&connector.control_client(&ep), &ep).await;
    let elapsed = started.elapsed();

    assert!(result.is_err());
    assert!(elapsed >= Duration::from_millis(250) && elapsed < Duration::from_millis(550), "{elapsed:?}");
}
