use serde::de::DeserializeOwned;

use crate::error::ConnectError;

/// Reads a JSON body from a response that must have HTTP status 200.
pub(crate) async fn read_json<T: DeserializeOwned>(response: reqwest::Response, what: &str) -> Result<T, ConnectError> {
    if response.status() != reqwest::StatusCode::OK {
        return Err(ConnectError::Network(format!("{what} returned HTTP {}", response.status())));
    }
    let bytes = response.bytes().await?;
    serde_json::from_slice(&bytes).map_err(|e| ConnectError::Network(format!("{what} reply is not JSON: {e}")))
}
