use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use tokio::sync::watch;

use crate::error::ConnectError;
use crate::model::{Endpoint, RelayPolicy, Target};
use crate::prober::Prober;
use crate::relay::{RelayEndpoint, RelaySource};
use crate::resolve::Resolver;
use crate::serv::ServClient;
use crate::tls::{ClientOptions, http_client};

/// How long `relay_targets()` waits for an unresolved QuickConnect target.
const RELAY_TARGETS_WAIT: Duration = Duration::from_secs(10);

type Targets = Vec<(String, u16)>;

#[derive(Debug, Clone)]
pub struct ConnectorConfig {
    /// Whether the Synology relay (group 5) may be used. Default `Ask`.
    pub relay_policy: RelayPolicy,
    /// Applied by the `Connector` to every pingpong.
    pub probe_timeout: Duration,
    pub max_failures: u32,
    pub max_region_redirects: u32,
    /// Total timeout of every request sent with `control_client`.
    pub control_timeout: Duration,
    /// A `transfer_client` request fails when no data arrives for this long.
    pub transfer_read_idle_timeout: Duration,
    /// Extra trusted root certificates (DER). Tests only; production passes an empty list.
    pub extra_roots: Vec<Vec<u8>>,
    /// The HostApp's loopback relay. While it names a live relay, every connection goes
    /// through it. Default `None`.
    pub relay: Option<Arc<RelaySource>>,
}

impl Default for ConnectorConfig {
    fn default() -> Self {
        Self {
            relay_policy: RelayPolicy::Ask,
            probe_timeout: Duration::from_secs(3),
            max_failures: 3,
            max_region_redirects: 2,
            control_timeout: Duration::from_secs(10),
            transfer_read_idle_timeout: Duration::from_secs(60),
            extra_roots: Vec::new(),
            relay: None,
        }
    }
}

type Resolution = Shared<BoxFuture<'static, Result<Endpoint, ConnectError>>>;

/// The newest resolution. Every generation change replaces or clears it, so it never
/// belongs to a generation older than the current one.
struct InFlight {
    id: u64,
    result: Resolution,
    relay: Option<RelayEndpoint>,
}

struct State {
    cached: Option<Endpoint>,
    failures: u32,
    generation: u64,
    next_id: u64,
    in_flight: Option<InFlight>,
    relay_policy: RelayPolicy,
    /// What `RelaySource::current()` returned last time.
    relay: Option<RelayEndpoint>,
}

impl State {
    fn new(relay_policy: RelayPolicy) -> Self {
        Self { cached: None, failures: 0, generation: 0, next_id: 0, in_flight: None, relay_policy, relay: None }
    }

    /// Drops the cache; results of resolutions started before this call are not cached.
    fn next_generation(&mut self) {
        self.cached = None;
        self.generation += 1;
    }
}

struct Inner {
    resolver: Resolver,
    max_failures: u32,
    state: Mutex<State>,
    /// Every candidate `host:port` of the latest Serv.php replies; `None` until one arrived.
    targets: watch::Sender<Option<Targets>>,
}

impl Inner {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("connector state lock")
    }

    fn finish(&self, id: u64, generation: u64, result: &Result<Endpoint, ConnectError>) {
        let mut state = self.state();
        if state.in_flight.as_ref().is_some_and(|f| f.id == id) {
            state.in_flight = None;
        }
        if let Ok(endpoint) = result
            && state.generation == generation
        {
            state.cached = Some(endpoint.clone());
            state.failures = 0;
        }
    }
}

/// Finds, caches and re-finds a verified DSM HTTPS endpoint.
pub struct Connector {
    inner: Arc<Inner>,
    runtime: tokio::runtime::Handle,
    relay: Option<Arc<RelaySource>>,
    extra_roots: Vec<Vec<u8>>,
    control_timeout: Duration,
    transfer_read_idle_timeout: Duration,
    control: ClientSlot,
    transfer: ClientSlot,
}

impl Connector {
    /// Must be called inside a tokio runtime: `network_changed()` spawns on it.
    pub fn new(target: Target, cfg: ConnectorConfig, serv: Arc<dyn ServClient>, prober: Arc<dyn Prober>) -> Self {
        let resolver = Resolver {
            target,
            serv,
            prober,
            probe_timeout: cfg.probe_timeout,
            max_region_redirects: cfg.max_region_redirects,
        };
        Self {
            inner: Arc::new(Inner {
                resolver,
                max_failures: cfg.max_failures,
                state: Mutex::new(State::new(cfg.relay_policy)),
                targets: watch::Sender::new(None),
            }),
            runtime: tokio::runtime::Handle::current(),
            relay: cfg.relay,
            extra_roots: cfg.extra_roots,
            control_timeout: cfg.control_timeout,
            transfer_read_idle_timeout: cfg.transfer_read_idle_timeout,
            control: ClientSlot::default(),
            transfer: ClientSlot::default(),
        }
    }

    /// A failed resolution that went through the relay checks whether the relay still listens.
    pub async fn endpoint(&self) -> Result<Endpoint, ConnectError> {
        self.observe_relay();
        let (resolution, relay) = {
            let mut state = self.inner.state();
            if let Some(endpoint) = &state.cached {
                return Ok(endpoint.clone());
            }
            match &state.in_flight {
                Some(f) => (f.result.clone(), f.relay.clone()),
                None => (self.start(&mut state), state.relay.clone()),
            }
        };
        let result = resolution.await;
        if result.is_err()
            && let Some(relay) = relay
        {
            self.check_relay(&relay);
        }
        result
    }

    pub fn report_success(&self) {
        self.inner.state().failures = 0;
    }

    /// While the relay file names a relay, also checks whether that relay still listens.
    pub fn report_failure(&self) {
        {
            let mut state = self.inner.state();
            state.failures += 1;
            if state.failures >= self.inner.max_failures {
                state.cached = None;
            }
        }
        if let Some(relay) = self.relay.as_ref().and_then(|source| source.current()) {
            self.check_relay(&relay);
        }
    }

    pub fn network_changed(&self) {
        self.observe_relay();
        let mut state = self.inner.state();
        state.next_generation();
        let _background = self.start(&mut state);
    }

    /// Changes whether the Synology relay may be used. Drops the cache; the next
    /// `endpoint()` resolves again with the new policy.
    pub fn set_relay_policy(&self, policy: RelayPolicy) {
        let mut state = self.inner.state();
        state.relay_policy = policy;
        state.next_generation();
        state.in_flight = None;
    }

    /// The `host:port` of every address this connector may connect to. `Direct`: the target,
    /// without a network call. `QuickConnect`: every candidate of the latest Serv.php replies.
    /// Without any yet, one resolution starts (shared with `endpoint()`), and this returns
    /// when `get_server_info` answered, when the resolution ends, or after 10 seconds, with
    /// what is known then, which can be nothing.
    pub async fn relay_targets(&self) -> Vec<(String, u16)> {
        if let Target::Direct { host, port, .. } = &self.inner.resolver.target {
            return vec![(host.clone(), *port)];
        }
        let mut known = self.inner.targets.subscribe();
        if let Some(targets) = known.borrow_and_update().clone() {
            return targets;
        }
        self.observe_relay();
        let resolution = {
            let mut state = self.inner.state();
            match &state.in_flight {
                Some(f) => f.result.clone(),
                None => self.start(&mut state),
            }
        };
        let recorded = futures_util::future::select(Box::pin(known.wait_for(Option::is_some)), resolution);
        let _ = tokio::time::timeout(RELAY_TARGETS_WAIT, recorded).await;
        self.inner.targets.borrow().clone().unwrap_or_default()
    }

    /// Whether the relay file names a relay that is not marked dead.
    pub fn uses_relay(&self) -> bool {
        self.relay.as_ref().and_then(|source| source.current()).is_some()
    }

    /// TLS follows `ep.tls`. Every request has the total timeout `control_timeout`.
    /// Calls with the same endpoint and relay share one connection pool.
    pub fn control_client(&self, ep: &Endpoint) -> reqwest::Client {
        let relay = self.observe_relay();
        let options = ClientOptions { total: Some(self.control_timeout), read_idle: None, follow_redirects: true };
        self.control.get_or_build(ep, &relay, || http_client(&ep.tls, &self.extra_roots, options, relay.as_ref()).0)
    }

    /// TLS follows `ep.tls`. No total timeout; a request fails when no data is received
    /// for `transfer_read_idle_timeout`. Never shares a connection with `control_client`.
    pub fn transfer_client(&self, ep: &Endpoint) -> reqwest::Client {
        let relay = self.observe_relay();
        let options = ClientOptions { total: None, read_idle: Some(self.transfer_read_idle_timeout), follow_redirects: true };
        self.transfer.get_or_build(ep, &relay, || http_client(&ep.tls, &self.extra_roots, options, relay.as_ref()).0)
    }

    /// Reads the relay file. A value other than the last one drops the endpoint, the
    /// resolution in flight and both clients, as `set_relay_policy` does.
    fn observe_relay(&self) -> Option<RelayEndpoint> {
        let current = self.relay.as_ref().and_then(|source| source.current());
        let mut state = self.inner.state();
        if state.relay != current {
            state.relay = current.clone();
            self.forget(&mut state);
        }
        current
    }

    /// A relay whose port refuses connections is marked dead, and the endpoint and clients
    /// found or built through it are dropped. Never looks at error texts.
    fn check_relay(&self, relay: &RelayEndpoint) {
        if !relay.is_refused() {
            return;
        }
        tracing::info!("the relay refuses connections; connecting directly");
        if let Some(source) = &self.relay {
            source.mark_dead(relay);
        }
        let mut state = self.inner.state();
        if state.relay.as_ref() == Some(relay) {
            state.relay = None;
            self.forget(&mut state);
        }
    }

    fn forget(&self, state: &mut State) {
        state.next_generation();
        state.in_flight = None;
        self.control.clear();
        self.transfer.clear();
    }

    fn start(&self, state: &mut State) -> Resolution {
        let id = state.next_id;
        state.next_id += 1;
        let generation = state.generation;
        let relay_policy = state.relay_policy;
        let relay = state.relay.clone();
        let inner = self.inner.clone();
        let task_relay = relay.clone();
        let task = self.runtime.spawn(async move {
            let targets = inner.targets.clone();
            let record = move |known: Targets| {
                targets.send_replace(Some(known));
            };
            let result = inner.resolver.resolve(relay_policy, task_relay.as_ref(), &record).await;
            inner.finish(id, generation, &result);
            result
        });
        let result = async move {
            task.await
                .unwrap_or_else(|e| Err(ConnectError::Network(format!("resolution task failed: {e}"))))
        }
        .boxed()
        .shared();
        state.in_flight = Some(InFlight { id, result: result.clone(), relay });
        result
    }
}

type Slot = Option<(Endpoint, Option<RelayEndpoint>, reqwest::Client)>;

/// The client for the most recent endpoint and relay of one channel.
#[derive(Default)]
struct ClientSlot(Mutex<Slot>);

impl ClientSlot {
    fn get_or_build(
        &self,
        ep: &Endpoint,
        relay: &Option<RelayEndpoint>,
        build: impl FnOnce() -> reqwest::Client,
    ) -> reqwest::Client {
        let mut slot = self.lock();
        match slot.as_ref() {
            Some((cached, cached_relay, client)) if cached == ep && cached_relay == relay => client.clone(),
            _ => {
                let client = build();
                *slot = Some((ep.clone(), relay.clone(), client.clone()));
                client
            }
        }
    }

    fn clear(&self) {
        *self.lock() = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.0.lock().expect("client slot lock")
    }
}
