//! `CoreError` and the one mapping from every lower-layer error (spec 2611.0006, Interface Contract).
//! The matches have no wildcard arm, so a new upstream variant fails to compile here.

use drive_model::{DriveError, TaskError};
use sync_core::SyncError;
use syno_connect::ConnectError;

pub(crate) const FILES_API: &str = "SYNO.SynologyDrive.Files";

#[derive(uniffi::Error, thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("not authenticated")]
    NotAuthenticated,
    #[error("one-time password required")]
    OtpRequired,
    #[error("one-time password rejected")]
    OtpInvalid,
    #[error("only the Synology relay is left and it needs the user's consent")]
    RelayConsentRequired,
    #[error("certificate is not trusted")]
    CertificateUntrusted { sha256: String },
    #[error("certificate changed")]
    CertificateChanged { expected: String, actual: String },
    #[error("server unreachable: {detail}")]
    ServerUnreachable { detail: String },
    #[error("item not found")]
    NotFound,
    #[error("not a file")]
    NotAFile,
    #[error("not permitted")]
    NotPermitted,
    #[error("sync anchor expired")]
    AnchorExpired,
    #[error("invalid sync anchor")]
    InvalidAnchor,
    #[error("cancelled")]
    Cancelled,
    #[error("the NAS has no space left for this account")]
    QuotaExceeded,
    #[error("the NAS does not accept this name")]
    IllegalName,
    #[error("the account has no permission for this operation")]
    PermissionDenied,
    #[error("upload temporary file is still locked")]
    UploadLocked,
    #[error("NAS error {code} from {api}")]
    Api { code: i64, api: String },
    #[error("internal error: {detail}")]
    Internal { detail: String },
}

impl CoreError {
    pub(crate) fn internal(e: impl std::fmt::Display) -> Self {
        CoreError::Internal { detail: e.to_string() }
    }
}

/// `cause` is what `ConnectorTransport` recorded when `endpoint()` failed; it explains a
/// `DriveError::Network` that the `Transport` boundary could not carry.
pub(crate) fn from_drive(e: &DriveError, cause: Option<&ConnectError>) -> CoreError {
    match e {
        DriveError::InvalidCredentials | DriveError::OtpEnforced | DriveError::SessionExpired => {
            CoreError::NotAuthenticated
        }
        DriveError::OtpRequired => CoreError::OtpRequired,
        DriveError::OtpInvalid => CoreError::OtpInvalid,
        DriveError::NotFound => CoreError::NotFound,
        DriveError::Network(_) => match cause {
            Some(cause) => from_connect(cause),
            None => CoreError::ServerUnreachable { detail: e.to_string() },
        },
        DriveError::UploadLocked => CoreError::UploadLocked,
        DriveError::QuotaExceeded => CoreError::QuotaExceeded,
        DriveError::IllegalName => CoreError::IllegalName,
        DriveError::PermissionDenied => CoreError::PermissionDenied,
        DriveError::Cancelled => CoreError::Cancelled,
        DriveError::Api { code, api, .. } => CoreError::Api { code: *code, api: api.clone() },
        DriveError::UnsupportedVersion { .. } | DriveError::Journal(_) | DriveError::LocalIo(_) => {
            CoreError::internal(e)
        }
    }
}

/// The variant alone, for logs: a variant's fields can hold a host name or a path.
pub(crate) fn drive_error_name(e: &DriveError) -> &'static str {
    match e {
        DriveError::InvalidCredentials => "InvalidCredentials",
        DriveError::OtpRequired => "OtpRequired",
        DriveError::OtpInvalid => "OtpInvalid",
        DriveError::OtpEnforced => "OtpEnforced",
        DriveError::NotFound => "NotFound",
        DriveError::SessionExpired => "SessionExpired",
        DriveError::UnsupportedVersion { .. } => "UnsupportedVersion",
        DriveError::UploadLocked => "UploadLocked",
        DriveError::QuotaExceeded => "QuotaExceeded",
        DriveError::IllegalName => "IllegalName",
        DriveError::PermissionDenied => "PermissionDenied",
        DriveError::Api { .. } => "Api",
        DriveError::Network(_) => "Network",
        DriveError::Cancelled => "Cancelled",
        DriveError::Journal(_) => "Journal",
        DriveError::LocalIo(_) => "LocalIo",
    }
}

pub(crate) fn from_connect(e: &ConnectError) -> CoreError {
    match e {
        ConnectError::RelayConsentRequired { .. } => CoreError::RelayConsentRequired,
        ConnectError::CertificateUntrusted { sha256 } => {
            CoreError::CertificateUntrusted { sha256: hex::encode(sha256) }
        }
        ConnectError::CertificateChanged { expected, actual } => {
            CoreError::CertificateChanged { expected: hex::encode(expected), actual: hex::encode(actual) }
        }
        ConnectError::AliasNotFound
        | ConnectError::NasOffline
        | ConnectError::NasInfoNotFound
        | ConnectError::ServiceNotAllowed
        | ConnectError::ClientBanned
        | ConnectError::RelayDisabled
        | ConnectError::Violation
        | ConnectError::ClientTooOld
        | ConnectError::Unknown { .. }
        | ConnectError::TooManyRedirects
        | ConnectError::NoReachableCandidate { .. }
        | ConnectError::Network(_) => CoreError::ServerUnreachable { detail: e.to_string() },
    }
}

pub(crate) fn from_sync(e: &SyncError, cause: Option<&ConnectError>) -> CoreError {
    match e {
        SyncError::AnchorExpired => CoreError::AnchorExpired,
        SyncError::InvalidAnchor => CoreError::InvalidAnchor,
        SyncError::Drive(drive) => from_drive(drive, cause),
        SyncError::UnknownFolder(_) | SyncError::SchemaTooNew { .. } | SyncError::Corrupt(_) | SyncError::Db(_) => {
            CoreError::internal(e)
        }
    }
}

pub(crate) fn from_store(e: SyncError) -> CoreError {
    from_sync(&e, None)
}

pub(crate) fn from_task_errors(errors: &[TaskError]) -> CoreError {
    CoreError::Api { code: errors.first().map_or(0, |e| e.code), api: FILES_API.into() }
}

/// An operation's error before it becomes a `CoreError`; keeps `SessionExpired` visible to the
/// one re-login in `SessionKeeper`.
#[derive(Debug)]
pub(crate) enum Failure {
    Drive(DriveError),
    Sync(SyncError),
    Core(CoreError),
}

impl Failure {
    pub(crate) fn is_session_expired(&self) -> bool {
        matches!(
            self,
            Failure::Drive(DriveError::SessionExpired) | Failure::Sync(SyncError::Drive(DriveError::SessionExpired))
        )
    }

    pub(crate) fn into_core(self, cause: Option<&ConnectError>) -> CoreError {
        match self {
            Failure::Drive(e) => from_drive(&e, cause),
            Failure::Sync(e) => from_sync(&e, cause),
            Failure::Core(e) => e,
        }
    }
}

impl From<DriveError> for Failure {
    fn from(e: DriveError) -> Self {
        Failure::Drive(e)
    }
}

impl From<SyncError> for Failure {
    fn from(e: SyncError) -> Self {
        Failure::Sync(e)
    }
}

impl From<CoreError> for Failure {
    fn from(e: CoreError) -> Self {
        Failure::Core(e)
    }
}
