//! "Direct target resolves without Serv requests", "TLS rules never fall back to trust-all" (Direct target certificate errors) and "Serv client posts JSON over HTTPS",
//! against a local TLS server in real time.

mod support;

use std::sync::Arc;

use serde_json::json;
use support::fakes::FakeServ;
use support::pki::{Leaf, TestCa};
use support::server::{Reply, TestServer, pingpong_handler};
use syno_connect::{
    Candidate, ConnectError, Connector, ConnectorConfig, HttpsProber, HttpsServClient, Prober, Route, ServClient, Sha256, Target, TlsPolicy,
};

fn direct(server: &TestServer, host: &str, trusted_sha256: Option<Sha256>, extra_roots: Vec<Vec<u8>>) -> (Connector, Arc<FakeServ>) {
    let serv = FakeServ::new(|_, _, _| Err(ConnectError::Network("no Serv.php for direct targets".into())));
    let cfg = ConnectorConfig { extra_roots: extra_roots.clone(), ..ConnectorConfig::default() };
    let target = Target::Direct { host: host.into(), port: server.port, trusted_sha256 };
    let connector = Connector::new(target, cfg, serv.clone(), Arc::new(HttpsProber::new(extra_roots)));
    (connector, serv)
}

#[tokio::test]
async fn direct_target_with_a_trusted_ca_resolves_without_serv_php() {
    let ca = TestCa::new();
    let leaf = ca.issue(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;
    let (connector, serv) = direct(&server, "localhost", None, vec![ca.der()]);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::Direct);
    assert_eq!(endpoint.base_url, server.url("localhost"));
    assert_eq!(endpoint.server_id, None);
    assert!(serv.calls().is_empty());
    assert_eq!(server.requests()[0].path, support::server::PINGPONG);
}

#[tokio::test]
async fn system_trust_wins_over_a_stale_pin() {
    let ca = TestCa::new();
    let leaf = ca.issue(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;
    let (connector, _) = direct(&server, "localhost", Some([0; 32]), vec![ca.der()]);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::Direct);
}

#[tokio::test]
async fn untrusted_direct_certificate_reports_its_fingerprint_and_can_be_pinned() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;

    let (first, _) = direct(&server, "localhost", None, Vec::new());
    let error = first.endpoint().await.unwrap_err();
    assert_eq!(error, ConnectError::CertificateUntrusted { sha256: leaf.sha256() });

    let ConnectError::CertificateUntrusted { sha256 } = error else { unreachable!() };
    let (confirmed, _) = direct(&server, "localhost", Some(sha256), Vec::new());
    let endpoint = confirmed.endpoint().await.unwrap();
    assert_eq!(endpoint.route, Route::Direct);
}

#[tokio::test]
async fn changed_direct_certificate_reports_expected_and_actual() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;
    let (connector, _) = direct(&server, "localhost", Some([0; 32]), Vec::new());

    let error = connector.endpoint().await.unwrap_err();

    assert_eq!(error, ConnectError::CertificateChanged { expected: [0; 32], actual: leaf.sha256() });
}

async fn serv_server(reply: impl Fn() -> Reply + Send + Sync + 'static) -> (TestServer, TestCa) {
    let ca = TestCa::new();
    let leaf = ca.issue(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), move |_| reply()).await;
    (server, ca)
}

#[tokio::test]
async fn posts_json_as_text_plain_and_returns_errno_replies() {
    let (server, ca) = serv_server(|| Reply::json(r#"{"errno":4,"suberrno":1}"#)).await;
    let client = HttpsServClient::new(vec![ca.der()]);
    let body = json!({"version": 1, "command": "get_server_info", "serverID": "mynas"});

    let reply = client.post(&format!("localhost:{}", server.port), body.clone(), None).await.unwrap();

    assert_eq!(reply, json!({"errno": 4, "suberrno": 1}));
    let request = &server.requests()[0];
    assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/Serv.php"));
    assert_eq!(request.headers["content-type"], "text/plain");
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&request.body).unwrap(), body);
}

#[tokio::test]
async fn http_error_is_a_network_error() {
    let (server, ca) = serv_server(|| Reply::status(500, r#"{"errno":0}"#)).await;
    let client = HttpsServClient::new(vec![ca.der()]);

    let result = client.post(&format!("localhost:{}", server.port), json!({}), None).await;

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
}

#[tokio::test]
async fn non_json_body_is_a_network_error() {
    let (server, ca) = serv_server(|| Reply::json("<html>portal</html>")).await;
    let client = HttpsServClient::new(vec![ca.der()]);

    let result = client.post(&format!("localhost:{}", server.port), json!({}), None).await;

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
}

#[tokio::test]
async fn untrusted_certificate_is_a_network_error() {
    let leaf = Leaf::self_signed(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |_| Reply::json(r#"{"errno":0}"#)).await;
    let client = HttpsServClient::new(vec![TestCa::new().der()]);

    let result = client.post(&format!("localhost:{}", server.port), json!({}), None).await;

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn slow_reply_fails_at_the_total_timeout() {
    let short = std::time::Duration::from_millis(300);
    let (server, ca) = serv_server(move || Reply::json(r#"{"errno":0}"#).delayed(short * 2)).await;
    let client = HttpsServClient::with_timeout(vec![ca.der()], short);

    let started = std::time::Instant::now();
    let result = client.post(&format!("localhost:{}", server.port), json!({}), None).await;
    let elapsed = started.elapsed();

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
    assert!(elapsed >= std::time::Duration::from_millis(250) && elapsed < std::time::Duration::from_millis(550), "{elapsed:?}");
}

#[tokio::test]
async fn certificate_errors_are_reported_only_for_direct_targets() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), pingpong_handler).await;
    let prober = HttpsProber::new(Vec::new());
    let lan = Candidate { route: Route::LanIp, base_url: server.url("127.0.0.1"), tls: TlsPolicy::Pinned(vec![[7; 32]]) };
    let direct = Candidate { route: Route::Direct, ..lan.clone() };

    let lan_result = prober.pingpong(&lan, None).await;
    let direct_result = prober.pingpong(&direct, None).await;

    assert!(matches!(lan_result, Err(ConnectError::Network(_))), "{lan_result:?}");
    assert_eq!(direct_result, Err(ConnectError::CertificateChanged { expected: [7; 32], actual: leaf.sha256() }));
}

#[tokio::test]
async fn hardening_serv_php_redirect_is_not_followed() {
    let ca = TestCa::new();
    let leaf = ca.issue(&["localhost"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |req| match req.path.as_str() {
        "/Serv.php" => Reply::redirect("/moved"),
        _ => Reply::json(r#"{"errno":0}"#),
    })
    .await;
    let client = HttpsServClient::new(vec![ca.der()]);

    let result = client.post(&format!("localhost:{}", server.port), json!({}), None).await;

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn hardening_pingpong_redirect_is_not_followed() {
    let leaf = Leaf::self_signed(&["nas.invalid"]);
    let server = TestServer::with_cert(vec![leaf.cert.clone()], leaf.clone_key(), |req| match req.path.as_str() {
        support::server::PINGPONG => Reply::redirect("/moved"),
        _ => Reply::json(r#"{"success":true,"ezid":""}"#),
    })
    .await;
    let candidate = Candidate { route: Route::LanIp, base_url: server.url("127.0.0.1"), tls: TlsPolicy::Pinned(vec![leaf.sha256()]) };

    let result = HttpsProber::new(Vec::new()).pingpong(&candidate, None).await;

    assert!(matches!(result, Err(ConnectError::Network(_))), "{result:?}");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn hardening_plain_http_candidate_is_never_contacted() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = accepted.clone();
    let task = tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let base_url = url::Url::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let candidate = Candidate { route: Route::LanIp, base_url, tls: TlsPolicy::SystemRoots };

    let result = HttpsProber::new(Vec::new()).pingpong(&candidate, None).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(result.is_err());
    assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 0);
    task.abort();
}
