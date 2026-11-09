use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use url::Url;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub enum Body {
    Full(Vec<u8>),
    /// Sends the header with this Content-Length, then never sends the body.
    StallAfterHeaders(usize),
    /// Sends `len` bytes, one byte per `interval`.
    Drip { len: usize, interval: Duration },
}

pub struct Reply {
    pub status: u16,
    pub delay: Duration,
    pub body: Body,
    pub location: Option<String>,
}

impl Reply {
    pub fn json(body: &str) -> Reply {
        Reply::status(200, body)
    }

    pub fn status(status: u16, body: &str) -> Reply {
        Reply::body(status, Body::Full(body.as_bytes().to_vec()))
    }

    pub fn body(status: u16, body: Body) -> Reply {
        Reply { status, delay: Duration::ZERO, body, location: None }
    }

    /// `302 Found` to `location`.
    pub fn redirect(location: &str) -> Reply {
        Reply { location: Some(location.to_owned()), ..Reply::status(302, "") }
    }

    pub fn delayed(mut self, delay: Duration) -> Reply {
        self.delay = delay;
        self
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

/// A local HTTPS/1.1 server with keep-alive that counts accepted TCP connections.
pub struct TestServer {
    pub port: u16,
    accepted: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Request>>>,
    task: JoinHandle<()>,
}

impl TestServer {
    pub async fn start(config: ServerConfig, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let handler: Handler = Arc::new(handler);
        let task = tokio::spawn({
            let accepted = accepted.clone();
            let requests = requests.clone();
            async move {
                loop {
                    let (tcp, _) = listener.accept().await.unwrap();
                    accepted.fetch_add(1, Ordering::SeqCst);
                    let acceptor = acceptor.clone();
                    let handler = handler.clone();
                    let requests = requests.clone();
                    tokio::spawn(async move {
                        if let Ok(tls) = acceptor.accept(tcp).await {
                            serve(tls, handler, requests).await;
                        }
                    });
                }
            }
        });
        TestServer { port, accepted, requests, task }
    }

    pub async fn with_cert(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> TestServer {
        TestServer::start(server_config(chain, key), handler).await
    }

    pub fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn url(&self, host: &str) -> Url {
        Url::parse(&format!("https://{host}:{}", self.port)).unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn server_config(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> ServerConfig {
    ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap()
}

/// Presents `cert` but signs the handshake with `other_key`, which does not belong to `cert`.
/// Only the given TLS versions are offered.
pub fn server_config_with_foreign_key(
    cert: CertificateDer<'static>,
    other_key: PrivateKeyDer<'static>,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> ServerConfig {
    let provider = default_provider();
    let signing_key = provider.key_provider.load_private_key(other_key).unwrap();
    let certified = Arc::new(CertifiedKey::new(vec![cert], signing_key));
    ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(FixedKey(certified)))
}

#[derive(Debug)]
struct FixedKey(Arc<CertifiedKey>);

impl ResolvesServerCert for FixedKey {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

pub const PINGPONG: &str = "/webman/pingpong.cgi?action=cors&quickconnect=true";

/// Replies `{"success":true,"ezid":""}` to the pingpong path and 404 to anything else.
pub fn pingpong_handler(req: &Request) -> Reply {
    if req.method == "GET" && req.path == PINGPONG {
        Reply::json(r#"{"success":true,"ezid":""}"#)
    } else {
        Reply::status(404, "not found")
    }
}

async fn serve<S>(stream: S, handler: Handler, requests: Arc<Mutex<Vec<Request>>>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut stream = BufReader::new(stream);
    while let Some(request) = read_request(&mut stream).await {
        requests.lock().unwrap().push(request.clone());
        let reply = handler(&request);
        if write_reply(stream.get_mut(), reply).await.is_err() {
            return;
        }
    }
}

async fn read_request<S: tokio::io::AsyncRead + Unpin>(stream: &mut BufReader<S>) -> Option<Request> {
    let mut line = String::new();
    if stream.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        stream.read_line(&mut line).await.ok()?;
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        let (name, value) = trimmed.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    let len = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; len];
    stream.read_exact(&mut body).await.ok()?;
    Some(Request { method, path, headers, body })
}

async fn write_reply<S: tokio::io::AsyncWrite + Unpin>(stream: &mut S, reply: Reply) -> std::io::Result<()> {
    tokio::time::sleep(reply.delay).await;
    let location = reply.location.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
    let head = |len: usize| {
        format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\n{location}Content-Length: {len}\r\n\r\n", reply.status)
    };
    match reply.body {
        Body::Full(body) => {
            stream.write_all(head(body.len()).as_bytes()).await?;
            stream.write_all(&body).await?;
            stream.flush().await
        }
        Body::StallAfterHeaders(len) => {
            stream.write_all(head(len).as_bytes()).await?;
            stream.flush().await?;
            std::future::pending().await
        }
        Body::Drip { len, interval } => {
            stream.write_all(head(len).as_bytes()).await?;
            stream.flush().await?;
            for _ in 0..len {
                tokio::time::sleep(interval).await;
                stream.write_all(b"x").await?;
                stream.flush().await?;
            }
            Ok(())
        }
    }
}
