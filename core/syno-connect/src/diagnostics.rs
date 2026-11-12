//! Live-test helpers. Compiled only with the `live` feature.

use crate::error::ConnectError;
use crate::model::Candidate;
use crate::prober::PINGPONG_PATH;
use crate::tls::{ClientOptions, observed_http_client};

pub struct ChainObservation {
    /// The pingpong body, when the request passed `candidate.tls`.
    pub result: Result<String, ConnectError>,
    /// DER of every certificate the server presented, leaf first.
    pub presented_chain: Vec<Vec<u8>>,
    /// Whether `candidate.tls` accepted the presented chain; `None` without a handshake.
    pub accepted: Option<bool>,
}

/// Sends one pingpong with `candidate.tls` and reports the certificates the server presented.
pub async fn pingpong_with_chain(candidate: &Candidate) -> ChainObservation {
    let (client, observer) = observed_http_client(&candidate.tls, &[], ClientOptions { total: Some(std::time::Duration::from_secs(10)), ..ClientOptions::default() }, None);
    let result = match candidate.base_url.join(PINGPONG_PATH) {
        Ok(url) => match client.get(url).send().await {
            Ok(response) => response.text().await.map_err(ConnectError::from),
            Err(e) => Err(e.into()),
        },
        Err(e) => Err(ConnectError::Network(e.to_string())),
    };
    let presented = observer.last();
    ChainObservation {
        result,
        accepted: presented.as_ref().map(|p| p.accepted),
        presented_chain: presented.map(|p| p.chain).unwrap_or_default(),
    }
}
