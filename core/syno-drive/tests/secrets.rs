//! "Secrets never appear in output" in its own process: it installs a global `tracing` subscriber and `log` bridge.

#[allow(dead_code)]
#[path = "mock_nas/mod.rs"]
mod mock_nas;
#[allow(dead_code)]
#[path = "unit/support.rs"]
mod support;

use std::sync::{Arc, Mutex};

use drive_model::{DriveRead, FileId};
use secrecy::SecretString;
use syno_drive::{Credentials, DeviceToken, DriveClient, DriveConfig, Session};

use support::{PASSWORD, credentials, env};

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_all_logs() -> SharedBuffer {
    let buffer = SharedBuffer::default();
    let writer = buffer.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();
    tracing_log::LogTracer::init().unwrap();
    buffer
}

#[tokio::test]
async fn debug_output_and_logs_do_not_contain_secrets() {
    let logs = capture_all_logs();
    let env = env().await;
    env.nas.state().did = "unit-did-D".into();
    let device = DeviceToken { device_name: "mac".into(), did: SecretString::from("unit-did-D".to_owned()) };
    let creds = Credentials { device: Some(device.clone()), ..credentials() };

    let (session, _) = Session::connect(env.transport.clone(), creds.clone(), None).await.unwrap();
    let debug = format!("{creds:?} {device:?} {session:?}");
    let client = DriveClient::new(session, DriveConfig::default(), env.clock.clone());
    client.list(&FileId::from(env.nas.my_drive())).await.unwrap();
    env.nas.state().sessions.clear();
    client.list(&FileId::from(env.nas.my_drive())).await.unwrap();
    let logged = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();

    assert!(logged.contains("session expired"), "the subscriber did not capture syno-drive events");
    assert!(env.nas.state().sessions.len() == 1, "a re-login happened, so two sids were in play");
    for secret in [PASSWORD, "unit-did-D", "mock-sid-", "mock-token-"] {
        assert!(!debug.contains(secret), "Debug output contains {secret}");
        assert!(!logged.contains(secret), "log output contains {secret}");
    }
}
