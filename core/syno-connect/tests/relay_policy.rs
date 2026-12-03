//! "Ask policy requires consent before relay", "Deny policy records the relay refusal", "Allow policy uses system roots for relay", "Relay policy change invalidates the cache": the relay group is used only with the user's consent (`RelayPolicy`).

mod support;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use support::fakes::{
    FakeProber, FakeServ, Probe, connector, connector_with_relay, fixture, md5_hex, quickconnect, refused, server_id,
};
use syno_connect::{ConnectError, PingPong, RelayPolicy, Route, TlsPolicy};

const RELAY_DN: &str = "mynas.xx1.quickconnect.to";

/// Groups 1–4 have candidates that all fail; the relay answers with this NAS's ezid.
fn info_with_relay() -> Value {
    let mut info = fixture("server_info_dev");
    info["env"]["control_host"] = json!("ctl.example");
    info["service"]["relay_dn"] = json!(RELAY_DN);
    info["service"]["relay_port"] = json!(443);
    info
}

fn info_needing_a_tunnel() -> Value {
    let mut info = fixture("server_info_dev");
    info["env"]["control_host"] = json!("ctl.example");
    info
}

fn serv(info: Value) -> Arc<FakeServ> {
    FakeServ::new(move |_, _, body| match body["command"].as_str() {
        Some("get_server_info") => Ok(info.clone()),
        Some("request_tunnel") => Ok(json!({"errno": 0, "service": {"relay_dn": RELAY_DN, "relay_port": 443}})),
        _ => panic!("unexpected command"),
    })
}

/// Every non-relay candidate fails; the relay replies with `ezid` after `delay`.
fn relay_only_prober(ezid: String, delay: Duration) -> Arc<FakeProber> {
    FakeProber::new(move |c| match c.route {
        Route::Relay => Probe::After(delay, Ok(PingPong { success: true, ezid: ezid.clone() })),
        _ => Probe::now(refused()),
    })
}

fn relay_probes(prober: &FakeProber) -> usize {
    prober.calls().iter().filter(|c| c.candidate.route == Route::Relay).count()
}

#[tokio::test(start_paused = true)]
async fn ask_returns_consent_required_without_touching_the_relay() {
    for info in [info_with_relay(), info_needing_a_tunnel()] {
        let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
        let serv = serv(info);
        let connector = connector(quickconnect("mynas"), serv.clone(), prober.clone());

        let result = connector.endpoint().await;

        let Err(ConnectError::RelayConsentRequired { attempts }) = result else { panic!("{result:?}") };
        assert_eq!(attempts.len(), 4, "LanSmartDns, LanIp, WanSmartDns, WanIp");
        assert!(attempts.iter().all(|(route, _, _)| *route != Route::Relay));
        assert_eq!(serv.count("request_tunnel"), 0);
        assert_eq!(relay_probes(&prober), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn deny_records_the_refusal_without_touching_the_relay() {
    for info in [info_with_relay(), info_needing_a_tunnel()] {
        let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
        let serv = serv(info);
        let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober.clone(), RelayPolicy::Deny);

        let result = connector.endpoint().await;

        let Err(ConnectError::NoReachableCandidate { attempts }) = result else { panic!("{result:?}") };
        let (route, url, reason) = attempts.last().unwrap();
        assert_eq!((*route, url.as_str()), (Route::Relay, "https://ctl.example/Serv.php"));
        assert!(reason.contains("relay denied by policy"), "{reason}");
        assert_eq!(serv.count("request_tunnel"), 0);
        assert_eq!(relay_probes(&prober), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn allow_reaches_the_relay_with_system_roots_and_never_pins() {
    let info = info_with_relay();
    let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
    let connector = connector_with_relay(quickconnect("mynas"), serv(info), prober.clone(), RelayPolicy::Allow);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!((endpoint.route, &endpoint.tls), (Route::Relay, &TlsPolicy::SystemRoots));
    assert_eq!(endpoint.base_url.as_str(), format!("https://{RELAY_DN}/"));
    let relay_policies: Vec<TlsPolicy> =
        prober.calls().into_iter().filter(|c| c.candidate.route == Route::Relay).map(|c| c.candidate.tls).collect();
    assert_eq!(relay_policies, [TlsPolicy::SystemRoots]);
}

#[tokio::test(start_paused = true)]
async fn allow_still_checks_the_relay_ezid() {
    let prober = relay_only_prober(md5_hex("mynas"), Duration::ZERO);
    let connector = connector_with_relay(quickconnect("mynas"), serv(info_with_relay()), prober, RelayPolicy::Allow);

    let result = connector.endpoint().await;

    assert!(matches!(result, Err(ConnectError::NoReachableCandidate { .. })), "{result:?}");
}

#[tokio::test(start_paused = true)]
async fn denying_after_a_relay_endpoint_drops_the_cache() {
    let info = info_with_relay();
    let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
    let serv = serv(info);
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow);
    assert_eq!(connector.endpoint().await.unwrap().route, Route::Relay);

    connector.set_relay_policy(RelayPolicy::Deny);
    let after = connector.endpoint().await;

    assert_eq!(serv.count("get_server_info"), 2);
    assert!(matches!(after, Err(ConnectError::NoReachableCandidate { .. })), "{after:?}");
}

#[tokio::test(start_paused = true)]
async fn allowing_after_consent_required_reaches_the_relay() {
    let info = info_with_relay();
    let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
    let connector = connector(quickconnect("mynas"), serv(info), prober);
    assert!(matches!(connector.endpoint().await, Err(ConnectError::RelayConsentRequired { .. })));

    connector.set_relay_policy(RelayPolicy::Allow);

    assert_eq!(connector.endpoint().await.unwrap().route, Route::Relay);
}

#[tokio::test(start_paused = true)]
async fn result_of_a_resolution_running_during_a_policy_change_is_not_cached() {
    let info = info_with_relay();
    let id = server_id(&info);
    let prober = relay_only_prober(md5_hex(&id), Duration::from_secs(1));
    let serv = serv(info);
    let connector = Arc::new(connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow));
    let first = tokio::spawn({
        let connector = connector.clone();
        async move { connector.endpoint().await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    connector.set_relay_policy(RelayPolicy::Deny);
    let during = connector.endpoint().await;

    assert!(matches!(during, Err(ConnectError::NoReachableCandidate { .. })), "new policy applies at once: {during:?}");
    assert_eq!(first.await.unwrap().unwrap().route, Route::Relay);
    let after = connector.endpoint().await;
    assert!(matches!(after, Err(ConnectError::NoReachableCandidate { .. })), "old relay result is not cached: {after:?}");
    assert_eq!(serv.count("get_server_info"), 3);
}

#[tokio::test(start_paused = true)]
async fn relay_port_without_relay_dn_still_needs_request_tunnel() {
    let mut info = info_needing_a_tunnel();
    info["service"]["relay_ip"] = json!("198.51.100.9");
    info["service"]["relay_port"] = json!(443);
    let prober = relay_only_prober(md5_hex(&server_id(&info)), Duration::ZERO);
    let serv = serv(info);
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(serv.count("request_tunnel"), 1);
    assert_eq!(endpoint.base_url.host_str(), Some(RELAY_DN));
}

#[tokio::test(start_paused = true)]
async fn deny_with_an_invalid_control_host_still_records_the_refusal() {
    let mut info = info_needing_a_tunnel();
    info["env"]["control_host"] = json!("not a host");
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = connector_with_relay(quickconnect("mynas"), serv(info), prober, RelayPolicy::Deny);

    let Err(ConnectError::NoReachableCandidate { attempts }) = connector.endpoint().await else {
        panic!("expected NoReachableCandidate")
    };

    let (route, url, reason) = attempts.last().unwrap();
    assert_eq!((*route, url.as_str()), (Route::Relay, "https://global.quickconnect.to/Serv.php"));
    assert!(reason.contains("relay denied by policy"), "{reason}");
}
