//! Finds a reachable, correctly identified and TLS-verified DSM HTTPS endpoint
//! for a QuickConnect ID or a direct `host:port`.

mod candidates;
mod channels;
mod connector;
#[cfg(feature = "live")]
pub mod diagnostics;
mod error;
mod http;
mod model;
mod prober;
mod race;
mod relay;
mod resolve;
mod serv;
mod tls;

pub use connector::{Connector, ConnectorConfig};
pub use error::ConnectError;
pub use model::{Candidate, Endpoint, PingPong, RelayPolicy, Route, Sha256, Target, TlsPolicy};
pub use prober::{HttpsProber, Prober};
pub use relay::{RelayEndpoint, RelaySource};
pub use serv::{HttpsServClient, ServClient};
