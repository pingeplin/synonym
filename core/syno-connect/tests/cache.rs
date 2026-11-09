//! S7 (cache and invalidation) and S20 (concurrent callers and network changes),
//! with a fake `ServClient` and `Prober` on a paused clock.

mod support;

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Value, json};
use support::fakes::{FakeProber, FakeServ, Probe, connector, fixture, host_of, md5_hex, quickconnect, refused, server_id};
use syno_connect::{ConnectError, Connector, Endpoint, PingPong, Route};

const HOST_A: &str = "10-0-0-10.abcdefghijkl.direct.quickconnect.to";
const HOST_B: &str = "10-0-0-20.abcdefghijkl.direct.quickconnect.to";
const HOST_DEAD: &str = "10-0-0-30.abcdefghijkl.direct.quickconnect.to";

fn nas(host: &str, server_id: &str) -> Value {
    let mut info = fixture("server_info_dev");
    info["smartdns"]["lan"] = json!([host]);
    info["server"]["serverID"] = json!(server_id);
    info
}

/// The n-th `get_server_info` returns `infos[n]`; the last one repeats.
fn sequence(infos: Vec<Value>) -> Arc<FakeServ> {
    FakeServ::new(move |index, _, _| Ok(infos[index.min(infos.len() - 1)].clone()))
}

/// Only the LAN SmartDNS names answer, each after its own delay, with the ezid of its NAS.
fn lan_prober(answers: Vec<(&'static str, Duration, String)>) -> Arc<FakeProber> {
    FakeProber::new(move |c| {
        let host = host_of(c);
        match answers.iter().find(|(h, _, _)| *h == host) {
            Some((_, delay, id)) if c.route == Route::LanSmartDns => {
                Probe::After(*delay, Ok(PingPong { success: true, ezid: md5_hex(id) }))
            }
            _ => Probe::now(refused()),
        }
    })
}

struct Fixture {
    connector: Arc<Connector>,
    serv: Arc<FakeServ>,
    prober: Arc<FakeProber>,
}

fn two_nas(delay_a: Duration, delay_b: Duration) -> Fixture {
    let a = nas(HOST_A, "111111111");
    let b = nas(HOST_B, "222222222");
    let serv = sequence(vec![a.clone(), b.clone()]);
    let prober = lan_prober(vec![(HOST_A, delay_a, server_id(&a)), (HOST_B, delay_b, server_id(&b))]);
    let connector = Arc::new(connector(quickconnect("mynas"), serv.clone(), prober.clone()));
    Fixture { connector, serv, prober }
}

fn host(endpoint: &Result<Endpoint, ConnectError>) -> &str {
    endpoint.as_ref().unwrap().base_url.host_str().unwrap()
}

async fn settle(duration: Duration) {
    tokio::time::sleep(duration).await;
}

#[tokio::test(start_paused = true)]
async fn s7_cached_endpoint_is_returned_without_requests_even_a_day_later() {
    let f = two_nas(Duration::ZERO, Duration::ZERO);
    let first = f.connector.endpoint().await.unwrap();
    let probes = f.prober.calls().len();

    tokio::time::advance(Duration::from_secs(24 * 3600 + 1)).await;
    let second = f.connector.endpoint().await.unwrap();

    assert_eq!(second, first);
    assert_eq!(f.serv.calls().len(), 1);
    assert_eq!(f.prober.calls().len(), probes);
}

#[tokio::test(start_paused = true)]
async fn s7_network_change_resolves_in_the_background() {
    let f = two_nas(Duration::ZERO, Duration::from_millis(200));
    f.connector.endpoint().await.unwrap();

    f.connector.network_changed();
    settle(Duration::from_millis(1)).await;
    assert_eq!(f.serv.count("get_server_info"), 2);

    settle(Duration::from_millis(300)).await;
    let after = f.connector.endpoint().await;
    assert_eq!(host(&after), HOST_B);
    assert_eq!(f.serv.count("get_server_info"), 2);
}

#[tokio::test(start_paused = true)]
async fn s7_three_consecutive_failures_force_a_new_resolution() {
    let f = two_nas(Duration::ZERO, Duration::ZERO);
    f.connector.endpoint().await.unwrap();

    for _ in 0..3 {
        f.connector.report_failure();
    }
    let after = f.connector.endpoint().await;

    assert_eq!(f.serv.count("get_server_info"), 2);
    assert_eq!(host(&after), HOST_B);
}

#[tokio::test(start_paused = true)]
async fn s7_success_resets_the_failure_count() {
    let f = two_nas(Duration::ZERO, Duration::ZERO);
    f.connector.endpoint().await.unwrap();

    f.connector.report_failure();
    f.connector.report_failure();
    f.connector.report_success();
    f.connector.report_failure();
    let after = f.connector.endpoint().await;

    assert_eq!(f.serv.count("get_server_info"), 1);
    assert_eq!(host(&after), HOST_A);
}

#[tokio::test(start_paused = true)]
async fn s7_a_new_resolution_resets_the_failure_count() {
    let f = two_nas(Duration::ZERO, Duration::ZERO);
    f.connector.endpoint().await.unwrap();
    for _ in 0..3 {
        f.connector.report_failure();
    }
    f.connector.endpoint().await.unwrap();

    f.connector.report_failure();
    f.connector.report_failure();
    f.connector.endpoint().await.unwrap();

    assert_eq!(f.serv.count("get_server_info"), 2);
}

#[tokio::test(start_paused = true)]
async fn s20_concurrent_callers_share_one_resolution() {
    let f = two_nas(Duration::from_millis(500), Duration::ZERO);

    let results = join_all((0..5).map(|_| f.connector.endpoint())).await;

    assert_eq!(f.serv.count("get_server_info"), 1);
    let first = results[0].clone().unwrap();
    assert!(results.iter().all(|r| r.as_ref() == Ok(&first)));
}

#[tokio::test(start_paused = true)]
async fn s20_result_of_a_resolution_started_before_a_network_change_is_not_cached() {
    let f = two_nas(Duration::from_secs(1), Duration::from_millis(500));
    let first = tokio::spawn({
        let connector = f.connector.clone();
        async move { connector.endpoint().await }
    });
    settle(Duration::from_millis(100)).await;

    f.connector.network_changed();
    settle(Duration::from_millis(1)).await;
    assert_eq!(f.serv.count("get_server_info"), 2);

    assert_eq!(host(&first.await.unwrap()), HOST_A);
    assert_eq!(host(&f.connector.endpoint().await), HOST_B);
    assert_eq!(f.serv.count("get_server_info"), 2);
}

#[tokio::test(start_paused = true)]
async fn s20_caller_after_a_network_change_waits_for_the_new_resolution() {
    let f = two_nas(Duration::from_millis(500), Duration::from_secs(1));
    let first = tokio::spawn({
        let connector = f.connector.clone();
        async move { connector.endpoint().await }
    });
    settle(Duration::from_millis(100)).await;
    f.connector.network_changed();
    settle(Duration::from_millis(100)).await;

    let after = f.connector.endpoint().await;

    assert_eq!(host(&after), HOST_B);
    assert_eq!(host(&first.await.unwrap()), HOST_A);
    assert_eq!(f.serv.count("get_server_info"), 2);
}

#[tokio::test(start_paused = true)]
async fn s20_old_resolution_ending_first_does_not_hide_the_new_one() {
    let f = two_nas(Duration::from_millis(500), Duration::from_secs(1));
    let first = tokio::spawn({
        let connector = f.connector.clone();
        async move { connector.endpoint().await }
    });
    settle(Duration::from_millis(100)).await;
    f.connector.network_changed();
    settle(Duration::from_millis(500)).await;

    let after = f.connector.endpoint().await;

    assert_eq!(host(&first.await.unwrap()), HOST_A);
    assert_eq!(host(&after), HOST_B);
    assert_eq!(f.serv.count("get_server_info"), 2);
}

#[tokio::test(start_paused = true)]
async fn s20_failed_background_resolution_is_retried_by_the_next_caller() {
    let a = nas(HOST_A, "111111111");
    let dead = nas(HOST_DEAD, "333333333");
    let serv = sequence(vec![a.clone(), dead, a.clone()]);
    let prober = lan_prober(vec![(HOST_A, Duration::ZERO, server_id(&a))]);
    let connector = connector(quickconnect("mynas"), serv.clone(), prober);
    connector.endpoint().await.unwrap();

    connector.network_changed();
    settle(Duration::from_secs(10)).await;
    assert_eq!(serv.count("get_server_info"), 2);
    let after = connector.endpoint().await;

    assert_eq!(serv.count("get_server_info"), 3);
    assert_eq!(host(&after), HOST_A);
}
