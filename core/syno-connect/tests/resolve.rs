//! "First resolve asks global for server info", "Region redirect resends to the named site",
//! "Candidate groups are tried in order", "Fastest candidate in a group wins",
//! "Relay address comes from request tunnel", "Wrong ezid counts as a failed candidate",
//! "Silent candidate times out to next group", "Errno replies map to typed errors",
//! "Redirects stop after the limit",
//! "Failed relay tunnel is the last attempt": QuickConnect resolution with a fake `ServClient` and `Prober`
//! on a paused clock.

mod support;

use std::time::Duration;

use serde_json::{Value, json};
use support::fakes::{
    FakeProber, FakeServ, Probe, ProbeCall, ServCall, connector, connector_with_relay, fixture, host_of, md5_hex, pong_for, quickconnect,
    refused, server_id,
};
use syno_connect::{ConnectError, PingPong, RelayPolicy, Route, TlsPolicy};
use tokio::time::Instant;

fn edit(mut info: Value, f: impl FnOnce(&mut Value)) -> Value {
    f(&mut info);
    info
}

fn calls_of(calls: &[ProbeCall], route: Route) -> Vec<&ProbeCall> {
    calls.iter().filter(|c| c.candidate.route == route).collect()
}

#[tokio::test(start_paused = true)]
async fn first_endpoint_asks_global_for_dsm_https_with_fingerprints() {
    let info = fixture("server_info_dev");
    let id = server_id(&info);
    let serv = FakeServ::info(info);
    let prober = FakeProber::new({
        let id = id.clone();
        move |_| Probe::now(pong_for(&id))
    });
    let connector = connector(quickconnect("mynas"), serv.clone(), prober);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.server_id, Some(id));
    let first = &serv.calls()[0];
    assert_eq!(first.host, "global.quickconnect.to");
    for (key, value) in [
        ("command", json!("get_server_info")),
        ("serverID", json!("mynas")),
        ("id", json!("dsm_https")),
        ("get_ca_fingerprints", json!(true)),
        ("version", json!(1)),
    ] {
        assert_eq!(first.body[key], value, "{key}");
    }
}

#[tokio::test(start_paused = true)]
async fn region_redirect_resends_the_same_body_to_the_site() {
    let info = fixture("server_info_dev");
    let id = server_id(&info);
    let serv = FakeServ::new(move |_, host, _| match host {
        "global.quickconnect.to" => Ok(json!({"errno": 4, "sites": ["dec.quickconnect.to"]})),
        "dec.quickconnect.to" => Ok(info.clone()),
        other => panic!("unexpected host {other}"),
    });
    let connector = connector(quickconnect("mynas"), serv.clone(), FakeProber::new(move |_| Probe::now(pong_for(&id))));

    let endpoint = connector.endpoint().await;

    let calls = serv.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].host, "dec.quickconnect.to");
    assert_eq!(calls[1].body, calls[0].body);
    assert_eq!(endpoint.unwrap().route, Route::LanSmartDns);
}

#[tokio::test(start_paused = true)]
async fn groups_are_tried_in_order_and_only_after_the_previous_group_failed() {
    let info = fixture("server_info_full");
    let id = server_id(&info);
    let prober = FakeProber::new(move |c| match (c.route, host_of(c).as_str()) {
        (Route::LanSmartDns, "10-1-0-11.fullnas.direct.quickconnect.to") => Probe::After(Duration::from_secs(1), refused()),
        (Route::LanSmartDns, _) => Probe::After(Duration::from_secs(2), refused()),
        (Route::LanIp, _) => Probe::After(Duration::from_secs(1), refused()),
        (Route::Ddns, "nas.fqdn.example") => Probe::now(pong_for(&id)),
        _ => Probe::now(refused()),
    });
    let connector = connector(quickconnect("mynas"), FakeServ::info(info), prober.clone());
    let t0 = Instant::now();

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::Ddns);
    let calls = prober.calls();
    let group1_done = t0 + Duration::from_secs(2);
    assert!(calls.iter().filter(|c| c.candidate.route != Route::LanSmartDns).all(|c| c.at >= group1_done));
    assert!(calls_of(&calls, Route::Ddns).iter().all(|c| c.at >= group1_done + Duration::from_secs(1)));
    assert!(calls_of(&calls, Route::WanIp).is_empty() && calls_of(&calls, Route::Relay).is_empty());
}

#[tokio::test(start_paused = true)]
async fn fastest_candidate_of_a_group_wins_without_waiting_for_the_others() {
    let info = edit(fixture("server_info_full"), |i| i["smartdns"]["lan"] = json!([]));
    let id = server_id(&info);
    let prober = FakeProber::new(move |c| match host_of(c).as_str() {
        "10.1.0.11" => Probe::After(Duration::from_secs(2), pong_for(&id)),
        "10.1.0.12" => Probe::After(Duration::from_millis(500), pong_for(&id)),
        _ => Probe::now(refused()),
    });
    let connector = connector(quickconnect("mynas"), FakeServ::info(info), prober);
    let t0 = Instant::now();

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.base_url.host_str(), Some("10.1.0.12"));
    assert_eq!(t0.elapsed(), Duration::from_millis(500));
}

fn tunnel_reply() -> Value {
    json!({
        "command": "request_tunnel", "errno": 0, "version": 1,
        "service": {"port": 5443, "relay_dn": "relay.example", "relay_ip": "198.51.100.40", "relay_port": 40443}
    })
}

fn info_without_relay_address() -> Value {
    edit(fixture("server_info_dev"), |i| {
        i["env"]["control_host"] = json!("ctl.example");
        i["service"]["relay_dn"] = json!("relay-in-info.example");
        i["service"]["relay_port"] = json!(0);
    })
}

fn tunnel_serv(info: Value, tunnel: impl Fn() -> Result<Value, ConnectError> + Send + Sync + 'static) -> std::sync::Arc<FakeServ> {
    FakeServ::new(move |_, _, body| match body["command"].as_str() {
        Some("get_server_info") => Ok(info.clone()),
        Some("request_tunnel") => tunnel(),
        _ => panic!("unexpected command"),
    })
}

fn tunnel_call(calls: &[ServCall]) -> Option<&ServCall> {
    calls.iter().find(|c| c.command() == "request_tunnel")
}

#[tokio::test(start_paused = true)]
async fn request_tunnel_is_sent_after_groups_1_to_4_fail_and_its_relay_dn_uses_system_roots() {
    let info = info_without_relay_address();
    let id = server_id(&info);
    let serv = tunnel_serv(info, || Ok(tunnel_reply()));
    let prober = FakeProber::new(move |c| match c.route {
        Route::Relay => Probe::now(pong_for(&id)),
        _ => Probe::After(Duration::from_secs(1), refused()),
    });
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober.clone(), RelayPolicy::Allow);
    let t0 = Instant::now();

    let endpoint = connector.endpoint().await.unwrap();

    let calls = serv.calls();
    let tunnel = tunnel_call(&calls).expect("request_tunnel sent");
    let direct_probes: Vec<ProbeCall> = prober.calls().into_iter().filter(|c| c.candidate.route != Route::Relay).collect();
    assert_eq!(direct_probes.len(), 4, "LanSmartDns, LanIp, WanSmartDns, WanIp");
    assert!(direct_probes.iter().all(|c| c.at + Duration::from_secs(1) <= tunnel.at), "request_tunnel only after groups 1-4 failed");
    assert!(tunnel.at > t0);
    assert_eq!(tunnel.host, "ctl.example");
    for (key, value) in [("version", json!(1)), ("command", json!("request_tunnel")), ("serverID", json!("mynas")), ("id", json!("dsm_https"))] {
        assert_eq!(tunnel.body[key], value, "{key}");
    }
    let relays: Vec<(String, TlsPolicy)> = calls_of(&prober.calls(), Route::Relay)
        .iter()
        .map(|c| (c.candidate.base_url.to_string(), c.candidate.tls.clone()))
        .collect();
    assert_eq!(relays, [("https://relay.example:40443/".to_owned(), TlsPolicy::SystemRoots)], "relay_ip is not a candidate");
    assert_eq!((endpoint.route, endpoint.tls), (Route::Relay, TlsPolicy::SystemRoots));
}

#[tokio::test(start_paused = true)]
async fn observed_request_tunnel_reply_gives_one_relay_candidate_for_the_shared_host() {
    let info = fixture("server_info_dev");
    let serv = tunnel_serv(info, || Ok(fixture("request_tunnel_dev")));
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = connector_with_relay(quickconnect("mynas"), serv, prober.clone(), RelayPolicy::Allow);

    let result = connector.endpoint().await;

    assert!(matches!(result, Err(ConnectError::NoReachableCandidate { .. })));
    let relays: Vec<String> = calls_of(&prober.calls(), Route::Relay).iter().map(|c| c.candidate.base_url.to_string()).collect();
    assert_eq!(relays, ["https://mynas.tw3.quickconnect.to/"]);
}

#[tokio::test(start_paused = true)]
async fn relay_address_in_server_info_is_used_without_request_tunnel() {
    let info = fixture("server_info_full");
    let id = server_id(&info);
    let serv = tunnel_serv(info, || panic!("request_tunnel must not be sent"));
    let prober = FakeProber::new(move |c| match c.route {
        Route::Relay => Probe::now(pong_for(&id)),
        _ => Probe::now(refused()),
    });
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::Relay);
    assert_eq!(serv.count("request_tunnel"), 0);
}

#[tokio::test(start_paused = true)]
async fn no_request_tunnel_when_a_lan_candidate_answers() {
    let info = info_without_relay_address();
    let id = server_id(&info);
    let serv = tunnel_serv(info, || Ok(tunnel_reply()));
    let prober = FakeProber::new(move |_| Probe::now(pong_for(&id)));
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::LanSmartDns);
    assert_eq!(serv.count("request_tunnel"), 0);
}

#[tokio::test(start_paused = true)]
async fn wrong_ezid_marks_a_candidate_failed() {
    let info = fixture("server_info_full");
    let id = server_id(&info);
    let prober = FakeProber::new(move |c| match c.route {
        Route::LanIp => Probe::now(Ok(PingPong { success: true, ezid: md5_hex("mynas") })),
        Route::Relay => Probe::now(pong_for(&id)),
        _ => Probe::now(refused()),
    });
    let connector = connector_with_relay(quickconnect("mynas"), FakeServ::info(info), prober.clone(), RelayPolicy::Allow);

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::Relay);
    assert_eq!(calls_of(&prober.calls(), Route::LanIp).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn uppercase_ezid_is_accepted() {
    let info = fixture("server_info_dev");
    let ezid = md5_hex(&server_id(&info)).to_uppercase();
    let prober = FakeProber::new(move |_| Probe::now(Ok(PingPong { success: true, ezid: ezid.clone() })));
    let connector = connector(quickconnect("mynas"), FakeServ::info(info), prober);

    assert_eq!(connector.endpoint().await.unwrap().route, Route::LanSmartDns);
}

#[tokio::test(start_paused = true)]
async fn success_false_with_correct_ezid_is_a_failure() {
    let info = fixture("server_info_dev");
    let ezid = md5_hex(&server_id(&info));
    let prober = FakeProber::new(move |_| Probe::now(Ok(PingPong { success: false, ezid: ezid.clone() })));
    let connector = connector_with_relay(quickconnect("mynas"), FakeServ::info(info), prober, RelayPolicy::Deny);

    let result = connector.endpoint().await;

    assert!(matches!(result, Err(ConnectError::NoReachableCandidate { .. })), "{result:?}");
}

#[tokio::test(start_paused = true)]
async fn silent_candidate_times_out_after_probe_timeout() {
    let info = fixture("server_info_dev");
    let id = server_id(&info);
    let prober = FakeProber::new(move |c| match c.route {
        Route::LanSmartDns => Probe::Never,
        _ => Probe::now(pong_for(&id)),
    });
    let connector = connector(quickconnect("mynas"), FakeServ::info(info), prober);
    let t0 = Instant::now();

    let endpoint = connector.endpoint().await.unwrap();

    assert_eq!(endpoint.route, Route::LanIp);
    let elapsed = t0.elapsed();
    assert!(elapsed >= Duration::from_secs(3) && elapsed <= Duration::from_millis(3100), "{elapsed:?}");
}

#[tokio::test(start_paused = true)]
async fn errno_replies_map_to_errors() {
    let cases = [
        (json!({"errno": 4, "suberrno": 1}), ConnectError::AliasNotFound),
        (json!({"errno": 4, "suberrno": 0}), ConnectError::NasOffline),
        (json!({"errno": 4, "suberrno": 2}), ConnectError::NasInfoNotFound),
        (json!({"errno": 4, "suberrno": 3}), ConnectError::ServiceNotAllowed),
        (json!({"errno": 16}), ConnectError::ClientBanned),
        (json!({"errno": 19}), ConnectError::RelayDisabled),
        (json!({"errno": 30}), ConnectError::Violation),
        (json!({"errno": 31}), ConnectError::ClientTooOld),
        (json!({"errno": 99}), ConnectError::Unknown { errno: 99, suberrno: None }),
        (json!({"errno": 4}), ConnectError::Unknown { errno: 4, suberrno: None }),
        (json!({"errno": 4, "suberrno": 1, "sites": []}), ConnectError::AliasNotFound),
    ];
    for (reply, expected) in cases {
        let serv = FakeServ::new({
            let reply = reply.clone();
            move |_, _, _| Ok(reply.clone())
        });
        let connector = connector(quickconnect("mynas"), serv, FakeProber::new(|_| Probe::now(refused())));

        assert_eq!(connector.endpoint().await.unwrap_err(), expected, "{reply}");
    }
}

#[tokio::test(start_paused = true)]
async fn network_error_from_global_is_returned() {
    let serv = FakeServ::new(|_, _, _| Err(ConnectError::Network("offline".into())));
    let connector = connector(quickconnect("mynas"), serv, FakeProber::new(|_| Probe::now(refused())));

    assert!(matches!(connector.endpoint().await, Err(ConnectError::Network(_))));
}

#[tokio::test(start_paused = true)]
async fn redirects_stop_after_the_limit() {
    let serv = FakeServ::new(|index, _, _| Ok(json!({"errno": 4, "sites": [format!("site{index}.quickconnect.to")]})));
    let connector = connector(quickconnect("mynas"), serv.clone(), FakeProber::new(|_| Probe::now(refused())));

    let result = connector.endpoint().await;

    assert_eq!(result.unwrap_err(), ConnectError::TooManyRedirects);
    let hosts: Vec<String> = serv.calls().into_iter().map(|c| c.host).collect();
    assert_eq!(hosts, ["global.quickconnect.to", "site0.quickconnect.to", "site1.quickconnect.to"]);
}

async fn failed_tunnel_attempts(tunnel: impl Fn() -> Result<Value, ConnectError> + Send + Sync + 'static) -> Vec<(Route, String, String)> {
    let serv = tunnel_serv(info_without_relay_address(), tunnel);
    let connector = connector_with_relay(quickconnect("mynas"), serv, FakeProber::new(|_| Probe::now(refused())), RelayPolicy::Allow);
    match connector.endpoint().await {
        Err(ConnectError::NoReachableCandidate { attempts }) => {
            attempts.into_iter().map(|(r, u, why)| (r, u.to_string(), why)).collect()
        }
        other => panic!("expected NoReachableCandidate, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn relay_disabled_tunnel_is_the_last_attempt() {
    let attempts = failed_tunnel_attempts(|| Ok(json!({"command": "request_tunnel", "errno": 19}))).await;

    let (route, url, reason) = attempts.last().unwrap();
    assert_eq!((*route, url.as_str()), (Route::Relay, "https://ctl.example/Serv.php"));
    assert!(reason.contains("19"), "{reason}");
    assert_eq!(attempts.len(), 5);
}

#[tokio::test(start_paused = true)]
async fn tunnel_network_error_or_missing_relay_is_the_last_attempt() {
    let network = failed_tunnel_attempts(|| Err(ConnectError::Network("reset".into()))).await;
    let no_relay = failed_tunnel_attempts(|| Ok(json!({"command": "request_tunnel", "errno": 0, "service": {"relay_port": 0}}))).await;

    for attempts in [network, no_relay] {
        let (route, url, _) = attempts.last().unwrap();
        assert_eq!((*route, url.as_str()), (Route::Relay, "https://ctl.example/Serv.php"));
    }
}

#[tokio::test(start_paused = true)]
async fn invalid_control_host_still_records_the_relay_attempt() {
    let info = edit(info_without_relay_address(), |i| i["env"]["control_host"] = json!("not a host"));
    let serv = tunnel_serv(info, || Ok(json!({"command": "request_tunnel", "errno": 19})));
    let connector = connector_with_relay(quickconnect("mynas"), serv, FakeProber::new(|_| Probe::now(refused())), RelayPolicy::Allow);

    let Err(ConnectError::NoReachableCandidate { attempts }) = connector.endpoint().await else {
        panic!("expected NoReachableCandidate")
    };

    let (route, url, reason) = attempts.last().unwrap();
    assert_eq!((*route, url.as_str()), (Route::Relay, "https://global.quickconnect.to/Serv.php"));
    assert!(reason.contains("19"), "{reason}");
}

#[tokio::test(start_paused = true)]
async fn request_tunnel_goes_to_the_answering_site_without_control_host() {
    let info = edit(fixture("server_info_dev"), |i| {
        i["env"].as_object_mut().unwrap().remove("control_host");
    });
    let serv = FakeServ::new(move |_, host, body| match (host, body["command"].as_str()) {
        ("global.quickconnect.to", _) => Ok(json!({"errno": 4, "sites": ["dec.quickconnect.to"]})),
        (_, Some("get_server_info")) => Ok(info.clone()),
        _ => Ok(json!({"errno": 19})),
    });
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = connector_with_relay(quickconnect("mynas"), serv.clone(), prober, RelayPolicy::Allow);

    let result = connector.endpoint().await;

    assert!(matches!(result, Err(ConnectError::NoReachableCandidate { .. })), "{result:?}");
    let calls = serv.calls();
    assert_eq!(tunnel_call(&calls).expect("request_tunnel sent").host, "dec.quickconnect.to");
}
