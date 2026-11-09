use url::Url;

use crate::model::{Route, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectError {
    #[error("QuickConnect ID not found")]
    AliasNotFound,
    #[error("NAS is offline")]
    NasOffline,
    #[error("NAS information not found")]
    NasInfoNotFound,
    #[error("service not allowed")]
    ServiceNotAllowed,
    #[error("client banned by QuickConnect")]
    ClientBanned,
    #[error("relay disabled")]
    RelayDisabled,
    #[error("QuickConnect violation")]
    Violation,
    #[error("client too old")]
    ClientTooOld,
    #[error("QuickConnect error errno={errno} suberrno={suberrno:?}")]
    Unknown { errno: i64, suberrno: Option<i64> },
    #[error("too many QuickConnect region redirects")]
    TooManyRedirects,
    #[error("no reachable candidate ({} attempts)", attempts.len())]
    NoReachableCandidate { attempts: Vec<(Route, Url, String)> },
    #[error("only the Synology relay is left and it needs the user's consent ({} attempts)", attempts.len())]
    RelayConsentRequired { attempts: Vec<(Route, Url, String)> },
    #[error("certificate is not trusted")]
    CertificateUntrusted { sha256: Sha256 },
    #[error("certificate changed")]
    CertificateChanged { expected: Sha256, actual: Sha256 },
    #[error("network error: {0}")]
    Network(String),
}

impl ConnectError {
    pub(crate) fn from_errno(errno: i64, suberrno: Option<i64>) -> Self {
        match (errno, suberrno) {
            (4, Some(0)) => ConnectError::NasOffline,
            (4, Some(1)) => ConnectError::AliasNotFound,
            (4, Some(2)) => ConnectError::NasInfoNotFound,
            (4, Some(3)) => ConnectError::ServiceNotAllowed,
            (16, _) => ConnectError::ClientBanned,
            (19, _) => ConnectError::RelayDisabled,
            (30, _) => ConnectError::Violation,
            (31, _) => ConnectError::ClientTooOld,
            _ => ConnectError::Unknown { errno, suberrno },
        }
    }
}

impl From<reqwest::Error> for ConnectError {
    fn from(e: reqwest::Error) -> Self {
        ConnectError::Network(error_chain(&e.without_url()))
    }
}

pub(crate) fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = s.source();
    }
    text
}
