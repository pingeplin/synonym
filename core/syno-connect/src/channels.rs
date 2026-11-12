use std::sync::Mutex;
use std::time::Duration;

use crate::model::Endpoint;
use crate::relay::RelayEndpoint;
use crate::tls::{ClientOptions, http_client};

/// The control and transfer clients of one `Connector`, each cached for the most recent
/// endpoint and relay.
pub(crate) struct ChannelClients {
    extra_roots: Vec<Vec<u8>>,
    control_timeout: Duration,
    transfer_read_idle_timeout: Duration,
    control: ClientSlot,
    transfer: ClientSlot,
}

impl ChannelClients {
    pub(crate) fn new(extra_roots: Vec<Vec<u8>>, control_timeout: Duration, transfer_read_idle_timeout: Duration) -> Self {
        Self {
            extra_roots,
            control_timeout,
            transfer_read_idle_timeout,
            control: ClientSlot::default(),
            transfer: ClientSlot::default(),
        }
    }

    pub(crate) fn control(&self, ep: &Endpoint, relay: &Option<RelayEndpoint>) -> reqwest::Client {
        let options = ClientOptions { total: Some(self.control_timeout), read_idle: None, follow_redirects: true };
        self.control.get_or_build(ep, relay, || http_client(&ep.tls, &self.extra_roots, options, relay.as_ref()))
    }

    pub(crate) fn transfer(&self, ep: &Endpoint, relay: &Option<RelayEndpoint>) -> reqwest::Client {
        let options = ClientOptions { total: None, read_idle: Some(self.transfer_read_idle_timeout), follow_redirects: true };
        self.transfer.get_or_build(ep, relay, || http_client(&ep.tls, &self.extra_roots, options, relay.as_ref()))
    }

    pub(crate) fn clear(&self) {
        self.control.clear();
        self.transfer.clear();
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
