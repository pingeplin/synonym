use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};

use crate::error::ConnectError;
use crate::model::{Endpoint, RelayPolicy, Target};
use crate::prober::Prober;
use crate::resolve::Resolver;
use crate::serv::ServClient;
use crate::tls::{ClientOptions, http_client};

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
        }
    }
}

type Resolution = Shared<BoxFuture<'static, Result<Endpoint, ConnectError>>>;

/// The newest resolution. Every generation change replaces or clears it, so it never
/// belongs to a generation older than the current one.
struct InFlight {
    id: u64,
    result: Resolution,
}

struct State {
    cached: Option<Endpoint>,
    failures: u32,
    generation: u64,
    next_id: u64,
    in_flight: Option<InFlight>,
    relay_policy: RelayPolicy,
}

impl State {
    fn new(relay_policy: RelayPolicy) -> Self {
        Self { cached: None, failures: 0, generation: 0, next_id: 0, in_flight: None, relay_policy }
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
            }),
            runtime: tokio::runtime::Handle::current(),
            extra_roots: cfg.extra_roots,
            control_timeout: cfg.control_timeout,
            transfer_read_idle_timeout: cfg.transfer_read_idle_timeout,
            control: ClientSlot::default(),
            transfer: ClientSlot::default(),
        }
    }

    pub async fn endpoint(&self) -> Result<Endpoint, ConnectError> {
        let resolution = {
            let mut state = self.inner.state();
            if let Some(endpoint) = &state.cached {
                return Ok(endpoint.clone());
            }
            match &state.in_flight {
                Some(f) => f.result.clone(),
                None => self.start(&mut state),
            }
        };
        resolution.await
    }

    pub fn report_success(&self) {
        self.inner.state().failures = 0;
    }

    pub fn report_failure(&self) {
        let mut state = self.inner.state();
        state.failures += 1;
        if state.failures >= self.inner.max_failures {
            state.cached = None;
        }
    }

    pub fn network_changed(&self) {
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

    /// TLS follows `ep.tls`. Every request has the total timeout `control_timeout`.
    /// Calls with the same endpoint share one connection pool.
    pub fn control_client(&self, ep: &Endpoint) -> reqwest::Client {
        let options = ClientOptions { total: Some(self.control_timeout), read_idle: None, follow_redirects: true };
        self.control.get_or_build(ep, || http_client(&ep.tls, &self.extra_roots, options).0)
    }

    /// TLS follows `ep.tls`. No total timeout; a request fails when no data is received
    /// for `transfer_read_idle_timeout`. Never shares a connection with `control_client`.
    pub fn transfer_client(&self, ep: &Endpoint) -> reqwest::Client {
        let options = ClientOptions { total: None, read_idle: Some(self.transfer_read_idle_timeout), follow_redirects: true };
        self.transfer.get_or_build(ep, || http_client(&ep.tls, &self.extra_roots, options).0)
    }

    fn start(&self, state: &mut State) -> Resolution {
        let id = state.next_id;
        state.next_id += 1;
        let generation = state.generation;
        let relay_policy = state.relay_policy;
        let inner = self.inner.clone();
        let task = self.runtime.spawn(async move {
            let result = inner.resolver.resolve(relay_policy).await;
            inner.finish(id, generation, &result);
            result
        });
        let result = async move {
            task.await
                .unwrap_or_else(|e| Err(ConnectError::Network(format!("resolution task failed: {e}"))))
        }
        .boxed()
        .shared();
        state.in_flight = Some(InFlight { id, result: result.clone() });
        result
    }
}

/// The client for the most recent endpoint of one channel.
#[derive(Default)]
struct ClientSlot(Mutex<Option<(Endpoint, reqwest::Client)>>);

impl ClientSlot {
    fn get_or_build(&self, ep: &Endpoint, build: impl FnOnce() -> reqwest::Client) -> reqwest::Client {
        let mut slot = self.0.lock().expect("client slot lock");
        match slot.as_ref() {
            Some((cached, client)) if cached == ep => client.clone(),
            _ => {
                let client = build();
                *slot = Some((ep.clone(), client.clone()));
                client
            }
        }
    }
}
