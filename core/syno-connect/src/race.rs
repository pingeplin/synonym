use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use md5::{Digest, Md5};

use crate::error::ConnectError;
use crate::model::Candidate;
use crate::prober::Prober;
use crate::relay::RelayEndpoint;

pub(crate) type Failure = (Candidate, ConnectError);

/// Expected `ezid` in a pingpong reply: md5 of the numeric serverID, lowercase hex.
pub(crate) fn ezid(server_id: &str) -> String {
    hex::encode(Md5::digest(server_id.as_bytes()))
}

pub(crate) struct Racer<'a> {
    pub prober: &'a dyn Prober,
    pub timeout: Duration,
    pub expected_ezid: Option<String>,
    pub relay: Option<&'a RelayEndpoint>,
}

impl Racer<'_> {
    /// Probes every candidate of one group at the same time. Returns the first candidate
    /// that passes, or all failures in candidate order.
    pub(crate) async fn race(&self, group: &[Candidate]) -> Result<Candidate, Vec<Failure>> {
        let mut pending: FuturesUnordered<_> = group
            .iter()
            .enumerate()
            .map(|(index, candidate)| async move { (index, self.probe(candidate).await) })
            .collect();
        let mut errors: Vec<Option<ConnectError>> = vec![None; group.len()];
        while let Some((index, result)) = pending.next().await {
            match result {
                Ok(()) => return Ok(group[index].clone()),
                Err(e) => errors[index] = Some(e),
            }
        }
        Err(group
            .iter()
            .cloned()
            .zip(errors.into_iter().flatten())
            .collect())
    }

    async fn probe(&self, candidate: &Candidate) -> Result<(), ConnectError> {
        let pong = tokio::time::timeout(self.timeout, self.prober.pingpong(candidate, self.relay))
            .await
            .map_err(|_| ConnectError::Network("pingpong timed out".into()))??;
        if !pong.success {
            return Err(ConnectError::Network("pingpong reported success=false".into()));
        }
        match &self.expected_ezid {
            Some(expected) if !pong.ezid.eq_ignore_ascii_case(expected) => {
                Err(ConnectError::Network("pingpong ezid does not match serverID".into()))
            }
            _ => Ok(()),
        }
    }
}
