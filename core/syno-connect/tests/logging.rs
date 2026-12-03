//! "Logs hide the QuickConnect ID and IPs": info-level logs never contain the QuickConnect ID or NAS IP addresses.

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::json;
use support::fakes::{FakeProber, FakeServ, Probe, connector, connector_with_relay, fixture, pong_for, quickconnect, refused, server_id};
use syno_connect::{RelayPolicy, Route};
use tracing_subscriber::fmt::MakeWriter;

const SECRET_ID: &str = "qc-secret-id";
const SECRET_IP: &str = "10.98.76.54";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(start_paused = true)]
async fn info_logs_do_not_contain_the_id_or_ips() {
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut info = fixture("server_info_dev");
    info["server"]["interface"] = json!([{"ip": SECRET_IP}]);
    info["smartdns"]["lan"] = json!([]);
    let id = server_id(&info);

    let reachable = connector(quickconnect(SECRET_ID), FakeServ::info(info.clone()), FakeProber::new(move |c| match c.route {
        Route::LanIp => Probe::now(pong_for(&id)),
        _ => Probe::now(refused()),
    }));
    let unreachable = connector_with_relay(
        quickconnect(SECRET_ID),
        FakeServ::info(info),
        FakeProber::new(|_| Probe::now(refused())),
        RelayPolicy::Deny,
    );

    assert_eq!(reachable.endpoint().await.unwrap().route, Route::LanIp);
    assert!(unreachable.endpoint().await.is_err());

    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("endpoint resolved") && text.contains("no reachable candidate"), "{text}");
    assert!(!text.contains(SECRET_ID), "{text}");
    assert!(!text.contains(SECRET_IP), "{text}");
}
