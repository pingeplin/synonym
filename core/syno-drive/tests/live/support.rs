use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use drive_model::DriveError;
use syno_connect::{Connector, ConnectorConfig, Endpoint, HttpsProber, HttpsServClient, Route, Target, TlsPolicy};
use syno_drive::{Channels, Transport};

pub struct LiveEnv {
    pub base_url: url::Url,
    pub account: String,
    pub password: String,
    pub cert_sha256: [u8; 32],
}

impl LiveEnv {
    pub fn from_env() -> Self {
        let var = |name: &str| {
            std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set; run through scripts/live-test-env.sh"))
        };
        let base_url = url::Url::parse(&var("HM_TEST_BASE_URL")).expect("HM_TEST_BASE_URL is not a URL");
        Self {
            base_url,
            account: var("HM_TEST_ACCOUNT"),
            password: var("HM_TEST_PASSWORD"),
            cert_sha256: parse_fingerprint(&var("HM_TEST_CERT_SHA256")),
        }
    }
}

fn parse_fingerprint(text: &str) -> [u8; 32] {
    let digits: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    assert_eq!(digits.len(), 64, "HM_TEST_CERT_SHA256 must be 32 hex bytes");
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).expect("hex digit");
    }
    out
}

/// Clients from `syno-connect` (the only place that may verify certificates, spec 2611.0003 "Core has no trust-all code"),
/// pinned to the leaf certificate's SHA-256. Its clients offer only HTTP/1.1, so aborting a request
/// closes the TCP connection ("Live upload and download resume").
pub struct PinnedTransport {
    channels: Channels,
}

impl PinnedTransport {
    pub fn new(env: &LiveEnv) -> Self {
        let host = env.base_url.host_str().expect("HM_TEST_BASE_URL has no host").to_owned();
        let port = env.base_url.port_or_known_default().expect("HM_TEST_BASE_URL has no port");
        let target = Target::Direct { host, port, trusted_sha256: Some(env.cert_sha256) };
        let connector = Connector::new(
            target,
            ConnectorConfig::default(),
            Arc::new(HttpsServClient::new(Vec::new())),
            Arc::new(HttpsProber::new(Vec::new())),
        );
        let endpoint = Endpoint {
            route: Route::Direct,
            base_url: env.base_url.clone(),
            tls: TlsPolicy::Pinned(vec![env.cert_sha256]),
            server_id: None,
        };
        Self {
            channels: Channels {
                base_url: env.base_url.clone(),
                control: connector.control_client(&endpoint),
                transfer: connector.transfer_client(&endpoint),
            },
        }
    }

    pub fn channels(&self) -> &Channels {
        &self.channels
    }
}

#[async_trait]
impl Transport for PinnedTransport {
    async fn current(&self) -> Result<Channels, DriveError> {
        Ok(self.channels.clone())
    }
    fn report_success(&self) {}
    fn report_failure(&self) {}
}

/// Write targets a live test may use: its own test folder (by path or `id:`) and items created inside it.
#[derive(Clone)]
pub struct WriteGuard {
    folder_path: String,
    ids: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl WriteGuard {
    pub fn new(folder_path: String, ids: impl IntoIterator<Item = String>) -> Self {
        assert!(folder_path.starts_with("/mydrive/hm-test-"), "not a test folder: {folder_path}");
        Self { folder_path, ids: Arc::new(std::sync::Mutex::new(ids.into_iter().collect())) }
    }

    pub fn adopt(&self, id: &str) {
        self.ids.lock().unwrap().insert(id.to_owned());
    }

    /// Panics, before any request is sent, when `target` (`id:X`, `id:X/name` or a path) is outside the test folder.
    pub fn check(&self, target: &str) {
        let inside = match target.strip_prefix("id:") {
            Some(rest) => self.ids.lock().unwrap().contains(rest.split('/').next().unwrap_or_default()),
            None => target == self.folder_path || target.starts_with(&format!("{}/", self.folder_path)),
        };
        assert!(inside, "refusing to write outside the test folder: {target}");
    }
}

#[test]
fn write_guard_refuses_targets_outside_the_test_folder() {
    let guard = WriteGuard::new("/mydrive/hm-test-0123456789abcdef".into(), ["111".to_owned()]);
    guard.adopt("222");
    for inside in [
        "/mydrive/hm-test-0123456789abcdef",
        "/mydrive/hm-test-0123456789abcdef/a/b.txt",
        "id:111",
        "id:111/x",
        "id:222",
    ] {
        guard.check(inside);
    }
    for outside in
        ["/mydrive", "/mydrive/hm-test-0123456789abcdef-other/x", "/team-folders/video/x", "id:333", "id:333/x"]
    {
        let refused = std::panic::catch_unwind(|| guard.check(outside)).is_err();
        assert!(refused, "accepted {outside}");
    }
}

pub fn test_folder_name() -> String {
    let bytes: [u8; 8] = rand::random();
    format!("hm-test-{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Runs `body` in its own task so that `cleanup` runs even when `body` panics.
pub async fn with_cleanup<B, C>(body: B, cleanup: C)
where
    B: Future<Output = ()> + Send + 'static,
    C: Future<Output = ()>,
{
    let outcome = tokio::spawn(body).await;
    cleanup.await;
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
    }
}
