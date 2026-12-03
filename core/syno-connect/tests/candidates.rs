//! "Candidates follow the per-group TLS table", "NULL and empty values add no candidates",
//! "Unusable fingerprints give an empty pin list", "Distinct external port adds a candidate",
//! "Total failure lists every attempt in order": which candidates are raced, with which TLS policy,
//! in which order.
//! The relay group is included, so these run with `RelayPolicy::Allow`.
//! Observed through the public API: every probe fails, so `NoReachableCandidate.attempts`
//! lists all candidates in order and the prober records each candidate's `TlsPolicy`.

mod support;

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use support::fakes::{FakeProber, FakeServ, Probe, connector_with_relay, fixture, quickconnect, refused};
use syno_connect::{ConnectError, RelayPolicy, Route, TlsPolicy};

#[derive(Debug, PartialEq)]
struct Planned {
    route: Route,
    url: String,
    tls: TlsPolicy,
}

fn planned(route: Route, url: &str, tls: &TlsPolicy) -> Planned {
    Planned { route, url: url.to_owned(), tls: tls.clone() }
}

async fn plan(info: Value) -> Vec<Planned> {
    let serv = FakeServ::info(info);
    let prober = FakeProber::new(|_| Probe::now(refused()));
    let connector = connector_with_relay(quickconnect("mynas"), serv, prober.clone(), RelayPolicy::Allow);

    let Err(ConnectError::NoReachableCandidate { attempts }) = connector.endpoint().await else {
        panic!("every candidate fails")
    };
    let tls: HashMap<String, TlsPolicy> = prober
        .calls()
        .into_iter()
        .map(|c| (c.candidate.base_url.to_string(), c.candidate.tls))
        .collect();
    attempts
        .into_iter()
        .filter(|(_, url, _)| url.path() != "/Serv.php")
        .map(|(route, url, _)| Planned { route, tls: tls[url.as_str()].clone(), url: url.to_string() })
        .collect()
}

fn edit(mut info: Value, f: impl FnOnce(&mut Value)) -> Value {
    f(&mut info);
    info
}

fn of(plan: &[Planned], route: Route) -> Vec<&Planned> {
    plan.iter().filter(|p| p.route == route).collect()
}

#[tokio::test(start_paused = true)]
async fn every_route_gets_its_url_and_tls_policy_in_group_order() {
    let pins = vec![[0x11; 32], [0x22; 32]];
    let pinned = TlsPolicy::Pinned(pins.clone());
    let then_pinned = TlsPolicy::SystemRootsThenPinned(pins.clone());
    let system = TlsPolicy::SystemRoots;

    let plan = plan(fixture("server_info_full")).await;

    assert_eq!(
        plan,
        vec![
            planned(Route::LanSmartDns, "https://10-1-0-11.fullnas.direct.quickconnect.to:5443/", &system),
            planned(Route::LanSmartDns, "https://10-1-0-12.fullnas.direct.quickconnect.to:5443/", &system),
            planned(Route::LanIp, "https://10.1.0.11:5443/", &pinned),
            planned(Route::LanIp, "https://10.1.0.12:5443/", &pinned),
            planned(Route::Ddns, "https://nas.ddns.example:5443/", &then_pinned),
            planned(Route::Ddns, "https://nas.fqdn.example:5443/", &then_pinned),
            planned(Route::WanSmartDns, "https://syn4-wan.fullnas.direct.quickconnect.to:5443/", &system),
            planned(Route::WanSmartDns, "https://syn4-wan.fullnas.direct.quickconnect.to:15443/", &system),
            planned(Route::WanIp, "https://203.0.113.20:5443/", &pinned),
            planned(Route::WanIp, "https://203.0.113.20:15443/", &pinned),
            planned(Route::Relay, "https://relay.example:40443/", &system),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn lan_smartdns_url_host_is_the_smartdns_name_used_for_sni() {
    let plan = plan(fixture("server_info_dev")).await;

    let lan = of(&plan, Route::LanSmartDns);
    assert_eq!(lan.len(), 1);
    assert_eq!(lan[0].url, "https://10-0-0-10.abcdefghijkl.direct.quickconnect.to:5443/");
}

#[tokio::test(start_paused = true)]
async fn null_empty_and_zero_values_produce_no_candidates() {
    let info = edit(fixture("server_info_full"), |i| {
        i["server"]["ddns"] = json!("NULL");
        i["server"]["fqdn"] = json!("");
        i["service"]["ext_port"] = json!(0);
        i["smartdns"]["lan"] = json!(["NULL", ""]);
        i["server"]["interface"][1]["ip"] = json!("NULL");
    });

    let plan = plan(info).await;

    assert!(of(&plan, Route::Ddns).is_empty());
    assert!(of(&plan, Route::LanSmartDns).is_empty());
    assert_eq!(of(&plan, Route::LanIp).len(), 1);
    let wan_ip: Vec<&str> = of(&plan, Route::WanIp).iter().map(|p| p.url.as_str()).collect();
    assert_eq!(wan_ip, ["https://203.0.113.20:5443/"]);
}

#[tokio::test(start_paused = true)]
async fn unusable_fingerprints_leave_pinned_policies_empty() {
    for fingerprints in [json!([]), json!(["zz", "1234"])] {
        let info = edit(fixture("server_info_full"), |i| i["server"]["ca_fingerprints"] = fingerprints.clone());

        let plan = plan(info).await;

        for route in [Route::LanIp, Route::WanIp] {
            assert!(of(&plan, route).iter().all(|p| p.tls == TlsPolicy::Pinned(vec![])), "{route:?} {fingerprints}");
        }
        assert!(of(&plan, Route::Ddns).iter().all(|p| p.tls == TlsPolicy::SystemRootsThenPinned(vec![])));
        assert_eq!(of(&plan, Route::Relay)[0].tls, TlsPolicy::SystemRoots);
    }
}

#[tokio::test(start_paused = true)]
async fn uppercase_fingerprint_equals_lowercase() {
    let upper = "AB".repeat(32);
    let info = edit(fixture("server_info_dev"), |i| i["server"]["ca_fingerprints"] = json!([upper]));

    let plan = plan(info).await;

    assert_eq!(of(&plan, Route::LanIp)[0].tls, TlsPolicy::Pinned(vec![[0xab; 32]]));
}

#[tokio::test(start_paused = true)]
async fn distinct_ext_port_adds_a_second_wan_candidate() {
    let info = edit(fixture("server_info_full"), |i| {
        i["service"]["port"] = json!(8443);
        i["service"]["ext_port"] = json!(18443);
    });

    let plan = plan(info).await;

    for route in [Route::WanSmartDns, Route::WanIp] {
        let ports: Vec<String> = of(&plan, route).iter().map(|p| p.url.rsplit(':').next().unwrap().to_owned()).collect();
        assert_eq!(ports, ["8443/", "18443/"], "{route:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn ext_port_equal_to_port_adds_nothing() {
    let info = edit(fixture("server_info_full"), |i| {
        i["service"]["port"] = json!(8443);
        i["service"]["ext_port"] = json!(8443);
    });

    let plan = plan(info).await;

    assert_eq!(of(&plan, Route::WanSmartDns).len(), 1);
    assert_eq!(of(&plan, Route::WanIp).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn attempts_follow_candidate_order_not_completion_order() {
    let serv = FakeServ::info(fixture("server_info_full"));
    let prober = FakeProber::new(|c| {
        let delay = match c.base_url.host_str() {
            Some("10.1.0.11") => Duration::from_millis(900),
            Some("10.1.0.12") => Duration::from_millis(100),
            _ => Duration::ZERO,
        };
        Probe::After(delay, Err(ConnectError::Network(format!("refused by {}", c.base_url))))
    });
    let connector = connector_with_relay(quickconnect("mynas"), serv, prober, RelayPolicy::Allow);

    let Err(ConnectError::NoReachableCandidate { attempts }) = connector.endpoint().await else {
        panic!("every candidate fails")
    };

    let order: Vec<(Route, String)> = attempts.iter().map(|(r, u, _)| (*r, u.host_str().unwrap().to_owned())).collect();
    assert_eq!(order[2..4], [(Route::LanIp, "10.1.0.11".to_owned()), (Route::LanIp, "10.1.0.12".to_owned())]);
    assert_eq!(attempts.len(), 11);
    for (_, url, reason) in &attempts {
        assert!(reason.ends_with(&format!("refused by {url}")), "{url} paired with {reason}");
    }
}
