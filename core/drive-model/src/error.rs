use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DriveError {
    #[error("invalid account or password")]
    InvalidCredentials,
    #[error("one-time password required")]
    OtpRequired,
    #[error("one-time password rejected")]
    OtpInvalid,
    #[error("two-factor authentication is enforced for this account")]
    OtpEnforced,
    #[error("item not found")]
    NotFound,
    #[error("session expired after one re-login")]
    SessionExpired,
    /// `min` and `max` are 0 when the NAS does not list the API at all.
    #[error("{api} {method} needs version {required}; NAS supports {min}..={max}")]
    UnsupportedVersion { api: String, method: String, required: u32, min: u32, max: u32 },
    #[error("upload temporary file is still locked")]
    UploadLocked,
    #[error("the NAS has no space left for this account")]
    QuotaExceeded,
    #[error("the NAS does not accept this name")]
    IllegalName,
    #[error("the account has no permission for this operation")]
    PermissionDenied,
    #[error("NAS error {code} from {api} {method}")]
    Api { code: i64, api: String, method: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
    #[error("upload journal error: {0}")]
    Journal(String),
    /// A local file could not be read or written. Not a network problem; do not retry it as one.
    #[error("local file error: {0}")]
    LocalIo(String),
}
