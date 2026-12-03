//! "LAN endpoint resolves within three seconds", "Live fingerprints pin the LAN leaf",
//! "Live relay works with system roots",
//! "Live WAN SmartDNS result is recorded" against the developer's NAS. Run with
//! `HM_TEST_QC_ID=<id> cargo test -p syno-connect --features live --test live -- --nocapture --test-threads 1`.
//! Read-only: no login, no writes. "Live relay works with system roots" allows the Synology relay and may send one `request_tunnel`.
//! Output never contains the ID, serverID, IP addresses, host names or fingerprints.
#![cfg(feature = "live")]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use syno_connect::diagnostics::pingpong_with_chain;
use syno_connect::{
    Candidate, ConnectError, Connector, ConnectorConfig, Endpoint, HttpsProber, HttpsServClient, RelayEndpoint, RelayPolicy, Route, ServClient, Target,
    TlsPolicy,
};
use url::Url;

const API_INFO: &str = "/webapi/query.cgi?api=SYNO.API.Info&version=1&method=query&query=SYNO.API.Auth";

fn qc_id() -> String {
    std::env::var("HM_TEST_QC_ID").expect("HM_TEST_QC_ID must hold the QuickConnect ID")
}

async fn server_info(id: &str) -> Value {
    let serv = HttpsServClient::new(Vec::new());
    let body = json!({"version": 1, "command": "get_server_info", "serverID": id, "id": "dsm_https", "get_ca_fingerprints": true});
    let mut host = "global.quickconnect.to".to_owned();
    for _ in 0..3 {
        let reply = serv.post(&host, body.clone(), None).await.unwrap();
        match reply["sites"].as_array().and_then(|s| s.first()).and_then(Value::as_str) {
            Some(site) if reply["errno"] == 4 => host = site.to_owned(),
            _ => return reply,
        }
    }
    panic!("too many redirects")
}

fn fingerprints(info: &Value) -> Vec<String> {
    info["server"]["ca_fingerprints"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn pins(info: &Value) -> Vec<[u8; 32]> {
    fingerprints(info)
        .iter()
        .filter_map(|f| hex::decode(f).ok()?.try_into().ok())
        .collect()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn spki_sha256(der: &[u8]) -> [u8; 32] {
    let (_, cert) = x509_parser::parse_x509_certificate(der).unwrap();
    sha256(cert.tbs_certificate.subject_pki.raw)
}

fn port(info: &Value) -> u16 {
    info["service"]["port"].as_u64().unwrap() as u16
}

fn url(host: &str, port: u16) -> Url {
    Url::parse(&format!("https://{host}:{port}")).unwrap()
}

/// Key names and value kinds only; ports and errno values are kept.
fn shape(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let keep = matches!(k.as_str(), "errno" | "suberrno" | "version" | "command" | "port" | "ext_port" | "relay_port" | "https_port");
                    (k.clone(), if keep { v.clone() } else { shape(v) })
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(shape).collect()),
        Value::String(s) => json!(format!("<string len {}>", s.len())),
        other => other.clone(),
    }
}

fn pingpong_ok(body: &str, info: &Value) -> bool {
    let reply: Value = serde_json::from_str(body).unwrap_or_default();
    let expected = hex::encode(md5::Md5::digest(info["server"]["serverID"].as_str().unwrap_or_default().as_bytes()));
    reply["success"] == true && reply["ezid"].as_str().is_some_and(|e| e.eq_ignore_ascii_case(&expected))
}

async fn api_info(connector: &Connector, ep: &Endpoint) -> bool {
    let response = connector.control_client(ep).get(ep.base_url.join(API_INFO).unwrap()).send().await;
    match response {
        Ok(r) => r
            .bytes()
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| v["success"] == true && v["data"]["SYNO.API.Auth"].is_object()),
        Err(_) => false,
    }
}

/// A short label for an error text. Raw texts may contain host names, so they are never printed.
fn error_kind(text: &str) -> &'static str {
    const KINDS: [(&str, &str); 8] = [
        ("certificate", "TLS certificate rejected"),
        ("refused", "connection refused"),
        ("timed out", "timeout"),
        ("dns", "DNS failure"),
        ("ezid", "ezid mismatch"),
        ("success=false", "pingpong success=false"),
        ("request_tunnel", "request_tunnel failed"),
        ("relay denied", "relay denied by policy"),
    ];
    let lower = text.to_lowercase();
    KINDS.iter().find(|(needle, _)| lower.contains(needle)).map_or("other error", |(_, kind)| kind)
}

fn live_connector(serv: Arc<dyn ServClient>, relay_policy: RelayPolicy) -> Connector {
    let cfg = ConnectorConfig { relay_policy, ..ConnectorConfig::default() };
    Connector::new(Target::QuickConnect { id: qc_id() }, cfg, serv, Arc::new(HttpsProber::new(Vec::new())))
}

#[tokio::test(flavor = "multi_thread")]
async fn lan_endpoint_within_three_seconds() {
    let connector = live_connector(Arc::new(HttpsServClient::new(Vec::new())), RelayPolicy::Ask);

    let started = Instant::now();
    let endpoint = connector.endpoint().await.unwrap();
    let elapsed = started.elapsed();
    let api_ok = api_info(&connector, &endpoint).await;

    println!("LAN endpoint resolves within three seconds: route={:?} elapsed={elapsed:?} tls={} api_info_ok={api_ok}", endpoint.route, policy_name(&endpoint.tls));
    assert!(matches!(endpoint.route, Route::LanSmartDns | Route::LanIp));
    assert!(elapsed <= Duration::from_secs(3));
    assert!(api_ok);
}

fn policy_name(tls: &TlsPolicy) -> &'static str {
    match tls {
        TlsPolicy::SystemRoots => "SystemRoots",
        TlsPolicy::Pinned(_) => "Pinned",
        TlsPolicy::SystemRootsThenPinned(_) => "SystemRootsThenPinned",
    }
}

fn describe_chain(chain: &[Vec<u8>], fingerprints: &[String]) -> Vec<String> {
    let index_of = |hash: [u8; 32]| fingerprints.iter().position(|f| f.eq_ignore_ascii_case(&hex::encode(hash)));
    chain
        .iter()
        .enumerate()
        .map(|(i, der)| format!("cert[{i}] der_matches_fp={:?} spki_matches_fp={:?}", index_of(sha256(der)), index_of(spki_sha256(der))))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn ca_fingerprints_pin_the_lan_ip_leaf() {
    let info = server_info(&qc_id()).await;
    let raw = fingerprints(&info);
    println!(
        "Live fingerprints pin the LAN leaf: ca_fingerprints: count={} lengths={:?} lowercase={:?} hex_only={:?}",
        raw.len(),
        raw.iter().map(String::len).collect::<Vec<_>>(),
        raw.iter().map(|f| *f == f.to_lowercase()).collect::<Vec<_>>(),
        raw.iter().map(|f| f.chars().all(|c| c.is_ascii_hexdigit())).collect::<Vec<_>>(),
    );
    let ips: Vec<String> = info["server"]["interface"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["ip"].as_str().map(str::to_owned))
        .collect();
    assert!(!ips.is_empty());

    for (n, ip) in ips.iter().enumerate() {
        let candidate = Candidate { route: Route::LanIp, base_url: url(ip, port(&info)), tls: TlsPolicy::Pinned(pins(&info)) };
        let seen = pingpong_with_chain(&candidate).await;
        let chain = describe_chain(&seen.presented_chain, &raw);
        let pong = seen.result.as_deref().is_ok_and(|b| pingpong_ok(b, &info));
        println!("Live fingerprints pin the LAN leaf: interface[{n}] chain_len={} {chain:?} pinned_accepted={:?} pingpong_ezid_ok={pong}", seen.presented_chain.len(), seen.accepted);

        let leaf = seen.presented_chain.first().expect("server presented a certificate");
        assert!(raw.iter().any(|f| f.eq_ignore_ascii_case(&hex::encode(sha256(leaf)))), "ca_fingerprints must contain SHA-256(leaf DER)");
        assert_eq!(seen.accepted, Some(true));
        assert!(pong);
    }
}

/// Forwards to `HttpsServClient`, removes every non-relay address from `get_server_info`,
/// and keeps the `request_tunnel` exchange for the report.
struct RelayOnly {
    inner: HttpsServClient,
    tunnel: Mutex<Option<(Value, Result<Value, ConnectError>)>>,
}

#[async_trait]
impl ServClient for RelayOnly {
    async fn post(&self, host: &str, body: Value, relay: Option<&RelayEndpoint>) -> Result<Value, ConnectError> {
        let mut reply = self.inner.post(host, body.clone(), relay).await;
        match body["command"].as_str() {
            Some("get_server_info") => {
                if let Ok(info) = reply.as_mut() {
                    info["smartdns"]["lan"] = json!([]);
                    info["smartdns"]["external"] = json!("NULL");
                    info["server"]["interface"] = json!([]);
                    info["server"]["external"]["ip"] = json!("NULL");
                    info["server"]["ddns"] = json!("NULL");
                    info["server"]["fqdn"] = json!("NULL");
                }
            }
            Some("request_tunnel") => *self.tunnel.lock().unwrap() = Some((body, reply.clone())),
            _ => {}
        }
        reply
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn allowed_relay_carries_dsm_https_with_system_roots() {
    let id = qc_id();
    let info = server_info(&id).await;
    let raw = fingerprints(&info);
    let has_relay = info["service"]["relay_port"].as_u64().unwrap_or(0) != 0;
    println!("Live relay works with system roots: get_server_info has relay address: {has_relay}");

    let serv = Arc::new(RelayOnly { inner: HttpsServClient::new(Vec::new()), tunnel: Mutex::new(None) });
    let connector = live_connector(serv.clone(), RelayPolicy::Allow);
    let result = connector.endpoint().await;

    if let Some((body, reply)) = serv.tunnel.lock().unwrap().clone() {
        let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
        println!("Live relay works with system roots: request_tunnel body keys: {keys:?}");
        println!("Live relay works with system roots: request_tunnel reply shape: {}", reply.as_ref().map(shape).unwrap_or_else(|e| json!(error_kind(&e.to_string()))));
    }
    match &result {
        Ok(endpoint) => {
            let pinned = Candidate { route: Route::Relay, base_url: endpoint.base_url.clone(), tls: TlsPolicy::Pinned(pins(&info)) };
            let seen = pingpong_with_chain(&pinned).await;
            println!(
                "Live relay works with system roots: relay certificate chain_len={} {:?}; Pinned(ca_fingerprints) accepted={:?}",
                seen.presented_chain.len(),
                describe_chain(&seen.presented_chain, &raw),
                seen.accepted,
            );
        }
        Err(ConnectError::NoReachableCandidate { attempts }) => {
            for (route, _, reason) in attempts {
                println!("Live relay works with system roots: attempt {route:?}: {}", error_kind(reason));
            }
        }
        Err(e) => println!("Live relay works with system roots: error: {}", error_kind(&e.to_string())),
    }

    let endpoint = result.expect("relay endpoint");
    let api_ok = api_info(&connector, &endpoint).await;
    println!("Live relay works with system roots: endpoint route={:?} tls={} api_info_ok={api_ok}", endpoint.route, policy_name(&endpoint.tls));
    assert_eq!((endpoint.route, &endpoint.tls), (Route::Relay, &TlsPolicy::SystemRoots));
    assert!(api_ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn wan_smartdns_with_system_roots() {
    let info = server_info(&qc_id()).await;
    let Some(name) = info["smartdns"]["external"].as_str().filter(|s| !s.is_empty() && *s != "NULL") else {
        println!("Live WAN SmartDNS result is recorded: no smartdns.external in server info");
        return;
    };
    let candidate = Candidate { route: Route::WanSmartDns, base_url: url(name, port(&info)), tls: TlsPolicy::SystemRoots };

    let seen = pingpong_with_chain(&candidate).await;

    match (&seen.accepted, &seen.result) {
        (None, Err(e)) => println!(
            "Live WAN SmartDNS result is recorded: no TLS handshake from the LAN ({}); cannot test from inside the LAN, premise #3 moves to \"Off-LAN endpoint uses a WAN route\"",
            error_kind(&e.to_string())
        ),
        (accepted, result) => {
            let pong = result.as_deref().is_ok_and(|b| pingpong_ok(b, &info));
            println!("Live WAN SmartDNS result is recorded: SystemRoots accepted={accepted:?} pingpong_ezid_ok={pong}");
            assert_eq!(*accepted, Some(true));
            assert!(pong);
        }
    }
}
