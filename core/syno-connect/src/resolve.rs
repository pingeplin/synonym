use std::sync::Arc;
use std::time::Duration;

use url::{Host, Url};

use crate::candidates::{direct_groups, direct_target, relay_group};
use crate::error::ConnectError;
use crate::model::{Candidate, Endpoint, RelayPolicy, Route, Sha256, Target};
use crate::prober::Prober;
use crate::race::{Failure, Racer, ezid};
use crate::relay::RelayEndpoint;
use crate::serv::ServClient;
use crate::serv::protocol::{GLOBAL_HOST, Reply, ServerInfo, get_server_info_body, present, request_tunnel_body};

type Attempt = (Route, Url, String);

/// Receives the `host:port` of every candidate a resolution learned from Serv.php: once after
/// `get_server_info`, and again with the relay of `request_tunnel` added.
pub(crate) type TargetSink<'a> = &'a (dyn Fn(Vec<(String, u16)>) + Send + Sync);

/// Turns a `Target` into a verified `Endpoint`. Holds no cache and no state.
pub(crate) struct Resolver {
    target: Target,
    serv: Arc<dyn ServClient>,
    prober: Arc<dyn Prober>,
    probe_timeout: Duration,
    max_region_redirects: u32,
}

struct ResolvedInfo {
    info: ServerInfo,
    answered_by: String,
}

impl Resolver {
    pub(crate) fn new(
        target: Target,
        serv: Arc<dyn ServClient>,
        prober: Arc<dyn Prober>,
        probe_timeout: Duration,
        max_region_redirects: u32,
    ) -> Self {
        Self { target, serv, prober, probe_timeout, max_region_redirects }
    }

    /// The `host:port` of the target when it is known without a network call.
    pub(crate) fn fixed_targets(&self) -> Option<Vec<(String, u16)>> {
        match &self.target {
            Target::Direct { host, port, .. } => Some(vec![(host.clone(), *port)]),
            Target::QuickConnect { .. } => None,
        }
    }

    /// Every pingpong and Serv.php request goes through `relay` when it is given.
    pub(crate) async fn resolve(
        &self,
        relay_policy: RelayPolicy,
        relay: Option<&RelayEndpoint>,
        record: TargetSink<'_>,
    ) -> Result<Endpoint, ConnectError> {
        match &self.target {
            Target::QuickConnect { id } => self.resolve_quickconnect(id, relay_policy, relay, record).await,
            Target::Direct { host, port, trusted_sha256 } => self.resolve_direct(host, *port, *trusted_sha256, relay).await,
        }
    }

    async fn resolve_quickconnect(
        &self,
        id: &str,
        relay_policy: RelayPolicy,
        relay: Option<&RelayEndpoint>,
        record: TargetSink<'_>,
    ) -> Result<Endpoint, ConnectError> {
        let ResolvedInfo { info, answered_by } = self.server_info(id, relay).await?;
        let groups = direct_groups(&info);
        let mut known: Vec<Candidate> = groups.iter().flatten().cloned().collect();
        known.extend(relay_group(&info.service));
        record(authorities(&known));
        let server_id = present(&info.server.server_id)
            .ok_or_else(|| ConnectError::Network("get_server_info reply has no serverID".into()))?
            .to_owned();
        if present(&info.server.pingpong_path).is_some() || present(&info.server.redirect_prefix).is_some() {
            tracing::debug!("ignoring non-empty pingpong_path or redirect_prefix; using the default pingpong path");
        }
        let racer = Racer {
            prober: self.prober.as_ref(),
            timeout: self.probe_timeout,
            expected_ezid: Some(ezid(&server_id)),
            relay,
        };
        let mut attempts = Vec::new();
        for group in groups {
            match racer.race(&group).await {
                Ok(winner) => return Ok(endpoint(winner, Some(server_id))),
                Err(failures) => attempts.extend(failures.into_iter().map(attempt)),
            }
        }
        let control_host = present(&info.env.control_host).unwrap_or(&answered_by);
        let relays = match relay_policy {
            RelayPolicy::Ask => {
                tracing::info!(attempts = attempts.len(), "relay needs the user's consent");
                return Err(ConnectError::RelayConsentRequired { attempts });
            }
            RelayPolicy::Deny => {
                push_relay_attempt(&mut attempts, control_host, "relay denied by policy".to_owned());
                Vec::new()
            }
            RelayPolicy::Allow if info.service.has_relay() => relay_group(&info.service),
            RelayPolicy::Allow => {
                let relays = self.request_tunnel(id, control_host, relay, &mut attempts).await;
                if !relays.is_empty() {
                    known.extend(relays.iter().cloned());
                    record(authorities(&known));
                }
                relays
            }
        };
        match racer.race(&relays).await {
            Ok(winner) => Ok(endpoint(winner, Some(server_id))),
            Err(failures) => {
                attempts.extend(failures.into_iter().map(attempt));
                Err(no_reachable(attempts))
            }
        }
    }

    async fn server_info(&self, id: &str, relay: Option<&RelayEndpoint>) -> Result<ResolvedInfo, ConnectError> {
        let body = get_server_info_body(id);
        let mut host = GLOBAL_HOST.to_owned();
        for _ in 0..=self.max_region_redirects {
            match Reply::parse(self.serv.post(&host, body.clone(), relay).await?)? {
                Reply::Info(info) => return Ok(ResolvedInfo { info: *info, answered_by: host }),
                Reply::Redirect(site) => {
                    tracing::debug!(site = %site, "QuickConnect region redirect");
                    host = site;
                }
                Reply::Error { errno, suberrno } => return Err(ConnectError::from_errno(errno, suberrno)),
            }
        }
        Err(ConnectError::TooManyRedirects)
    }

    async fn request_tunnel(
        &self,
        id: &str,
        control_host: &str,
        relay: Option<&RelayEndpoint>,
        attempts: &mut Vec<Attempt>,
    ) -> Vec<Candidate> {
        let failure = match self.serv.post(control_host, request_tunnel_body(id), relay).await.and_then(Reply::parse) {
            Ok(Reply::Info(tunnel)) => {
                let relays = relay_group(&tunnel.service);
                if !relays.is_empty() {
                    return relays;
                }
                "request_tunnel reply has no relay address".to_owned()
            }
            Ok(Reply::Error { errno, suberrno }) => format!(
                "request_tunnel failed: errno {errno}, suberrno {suberrno:?} ({})",
                ConnectError::from_errno(errno, suberrno)
            ),
            Ok(Reply::Redirect(_)) => "request_tunnel was redirected to another site".to_owned(),
            Err(e) => format!("request_tunnel failed: {e}"),
        };
        push_relay_attempt(attempts, control_host, failure);
        Vec::new()
    }

    async fn resolve_direct(
        &self,
        host: &str,
        port: u16,
        trusted_sha256: Option<Sha256>,
        relay: Option<&RelayEndpoint>,
    ) -> Result<Endpoint, ConnectError> {
        let candidate = direct_target(host, port, trusted_sha256)
            .ok_or_else(|| ConnectError::Network("invalid direct address".into()))?;
        let racer = Racer { prober: self.prober.as_ref(), timeout: self.probe_timeout, expected_ezid: None, relay };
        match racer.race(std::slice::from_ref(&candidate)).await {
            Ok(winner) => Ok(endpoint(winner, None)),
            Err(mut failures) => match failures.pop() {
                Some((_, e @ (ConnectError::CertificateUntrusted { .. } | ConnectError::CertificateChanged { .. }))) => Err(e),
                Some(failure) => Err(no_reachable(vec![attempt(failure)])),
                None => Err(no_reachable(Vec::new())),
            },
        }
    }
}

/// `host:port` of each candidate, in order, without repeats; IPv6 hosts without brackets.
fn authorities(candidates: &[Candidate]) -> Vec<(String, u16)> {
    let mut out: Vec<(String, u16)> = Vec::new();
    for c in candidates {
        let host = match c.base_url.host() {
            Some(Host::Domain(name)) => name.to_owned(),
            Some(Host::Ipv4(ip)) => ip.to_string(),
            Some(Host::Ipv6(ip)) => ip.to_string(),
            None => continue,
        };
        let Some(port) = c.base_url.port_or_known_default() else { continue };
        if !out.iter().any(|(h, p)| *h == host && *p == port) {
            out.push((host, port));
        }
    }
    out
}

fn endpoint(winner: Candidate, server_id: Option<String>) -> Endpoint {
    tracing::info!(route = ?winner.route, "endpoint resolved");
    tracing::debug!(url = %winner.base_url, "endpoint resolved");
    Endpoint { route: winner.route, base_url: winner.base_url, tls: winner.tls, server_id }
}

/// Records why group 5 has no candidate, against the control host's Serv.php URL.
/// A control host that is not a valid URL authority is recorded against global Serv.php.
fn push_relay_attempt(attempts: &mut Vec<Attempt>, control_host: &str, reason: String) {
    tracing::debug!(%reason, "no relay candidate");
    let (url, reason) = match Url::parse(&format!("https://{control_host}/Serv.php")) {
        Ok(url) => (url, reason),
        Err(_) => (
            Url::parse(&format!("https://{GLOBAL_HOST}/Serv.php")).expect("global Serv.php URL is valid"),
            format!("{reason} (control host is not a valid host name)"),
        ),
    };
    attempts.push((Route::Relay, url, reason));
}

fn attempt((candidate, error): Failure) -> Attempt {
    (candidate.route, candidate.base_url, error.to_string())
}

fn no_reachable(attempts: Vec<Attempt>) -> ConnectError {
    tracing::info!(attempts = attempts.len(), "no reachable candidate");
    for (route, url, reason) in &attempts {
        tracing::debug!(?route, %url, %reason, "candidate failed");
    }
    ConnectError::NoReachableCandidate { attempts }
}
