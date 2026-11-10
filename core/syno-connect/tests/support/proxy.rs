//! A local HTTP CONNECT proxy that records every CONNECT, in place of the HostApp's relay.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use syno_connect::RelayEndpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connect {
    pub authority: String,
    pub authorization: Option<String>,
}

#[derive(Clone, Copy)]
pub enum Answer {
    /// `200`, then bytes both ways to the routed address.
    Tunnel,
    /// This status code, then close.
    Status(u16),
}

#[derive(Default)]
struct Shared {
    accepted: AtomicUsize,
    connects: Mutex<Vec<Connect>>,
    routes: Mutex<HashMap<String, u16>>,
    sessions: Mutex<Vec<JoinHandle<()>>>,
}

pub struct FakeProxy {
    pub port: u16,
    shared: Arc<Shared>,
    listener: Option<JoinHandle<()>>,
}

impl FakeProxy {
    pub async fn start(answer: Answer) -> FakeProxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::default());
        let task = tokio::spawn({
            let shared = shared.clone();
            async move {
                loop {
                    let Ok((client, _)) = listener.accept().await else { return };
                    shared.accepted.fetch_add(1, Ordering::SeqCst);
                    let session = tokio::spawn(serve(client, answer, shared.clone()));
                    shared.sessions.lock().unwrap().push(session);
                }
            }
        });
        FakeProxy { port, shared, listener: Some(task) }
    }

    /// A tunnel to `host` reaches `127.0.0.1:<port>`. `127.0.0.1` itself always passes as is;
    /// any other host gets `502`.
    pub fn route(&self, host: &str, port: u16) {
        self.shared.routes.lock().unwrap().insert(host.to_owned(), port);
    }

    pub fn connects(&self) -> Vec<Connect> {
        self.shared.connects.lock().unwrap().clone()
    }

    /// Accepted TCP connections, including the connector's port checks.
    pub fn accepted(&self) -> usize {
        self.shared.accepted.load(Ordering::SeqCst)
    }

    pub fn endpoint(&self, token: [u8; 32]) -> RelayEndpoint {
        RelayEndpoint::new(self.port, token)
    }

    /// Stops listening and ends every tunnel: afterwards the port refuses connections.
    pub async fn close(mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort();
            let _ = listener.await;
        }
        let sessions: Vec<_> = self.shared.sessions.lock().unwrap().drain(..).collect();
        for session in sessions {
            session.abort();
            let _ = session.await;
        }
    }
}

impl Drop for FakeProxy {
    fn drop(&mut self) {
        if let Some(listener) = &self.listener {
            listener.abort();
        }
        for session in self.shared.sessions.lock().unwrap().iter() {
            session.abort();
        }
    }
}

async fn serve(mut client: TcpStream, answer: Answer, shared: Arc<Shared>) {
    let Some(head) = read_head(&mut client).await else { return };
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let (Some("CONNECT"), Some(authority)) = (parts.next(), parts.next()) else {
        let _ = client.write_all(b"HTTP/1.1 405 X\r\nContent-Length: 0\r\n\r\n").await;
        return;
    };
    let authorization = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("proxy-authorization"))
        .map(|(_, value)| value.trim().to_owned());
    shared.connects.lock().unwrap().push(Connect { authority: authority.to_owned(), authorization });
    let status = match answer {
        Answer::Status(code) => code,
        Answer::Tunnel => match upstream(authority, &shared).await {
            Some(mut upstream) => {
                if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.is_ok() {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
                return;
            }
            None => 502,
        },
    };
    let _ = client.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n").as_bytes()).await;
}

async fn upstream(authority: &str, shared: &Shared) -> Option<TcpStream> {
    let (host, port) = authority.rsplit_once(':')?;
    let port = match shared.routes.lock().unwrap().get(host) {
        Some(&routed) => routed,
        None if host == "127.0.0.1" => port.parse().ok()?,
        None => return None,
    };
    TcpStream::connect(("127.0.0.1", port)).await.ok()
}

/// Reads one byte at a time, so no byte after the head is consumed.
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        if stream.read(&mut byte).await.ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    String::from_utf8(head).ok()
}
