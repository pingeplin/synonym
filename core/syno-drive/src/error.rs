use drive_model::DriveError;

use crate::api_info::{Endpoint, FILES, TEAM_FOLDERS};
use crate::raw::RawError;

/// DSM common codes for an expired session, never observed [ASSUMPTION].
const DSM_SESSION_EXPIRED: [i64; 3] = [106, 107, 119];
/// Measured for a logged-out session (live-probe-2026-11-09.md §7.3b), replacing design premise #9.
/// 1002 is also returned without any session, so it is not specific to expiry.
const FILES_LOGGED_OUT: i64 = 1002;
const TEAM_FOLDERS_LOGGED_OUT: i64 = 105;

pub(crate) const UPLOAD_LOCKED: i64 = 1054;
const FILES_NOT_FOUND: i64 = 1003;

/// Codes that make `Session` log in again once (spec 2611.0004 "Session 過期的錯誤碼").
pub(crate) fn is_session_expired(endpoint: Endpoint, code: i64) -> bool {
    DSM_SESSION_EXPIRED.contains(&code)
        || (endpoint.api == FILES && code == FILES_LOGGED_OUT)
        || (endpoint.api == TEAM_FOLDERS && code == TEAM_FOLDERS_LOGGED_OUT)
}

/// The error for an expiry code that came back after the one re-login: the original error.
/// 1002 and 105 are not expiry-specific, so they stay `Api`; 106/107/119 mean expired.
pub(crate) fn still_expired(endpoint: Endpoint, code: i64) -> DriveError {
    if DSM_SESSION_EXPIRED.contains(&code) { DriveError::SessionExpired } else { api_error(endpoint, code) }
}

pub(crate) fn api_error(endpoint: Endpoint, code: i64) -> DriveError {
    if endpoint.api == FILES && code == FILES_NOT_FOUND {
        return DriveError::NotFound;
    }
    DriveError::Api { code, api: endpoint.api.to_owned(), method: endpoint.method.to_owned() }
}

/// DSM Login Web API Guide [L]; none of these codes is measured yet (S33, S44 not run).
pub(crate) fn login_error(endpoint: Endpoint, code: i64) -> DriveError {
    match code {
        400 => DriveError::InvalidCredentials,
        403 => DriveError::OtpRequired,
        404 => DriveError::OtpInvalid,
        406 => DriveError::OtpEnforced,
        _ => api_error(endpoint, code),
    }
}

pub(crate) fn from_raw(endpoint: Endpoint, error: RawError) -> DriveError {
    match error {
        RawError::Network(message) => DriveError::Network(message),
        RawError::Malformed(message) => unexpected(endpoint, message),
        RawError::Api { code } => api_error(endpoint, code),
    }
}

/// A response that is not what the measured API returns. `DriveError` has no decode variant,
/// so it is reported as `Network`, like a proxy page instead of the NAS answer.
pub(crate) fn unexpected(endpoint: Endpoint, detail: impl std::fmt::Display) -> DriveError {
    DriveError::Network(format!("unexpected response from {} {}: {detail}", endpoint.api, endpoint.method))
}

pub(crate) fn local_io(e: std::io::Error) -> DriveError {
    DriveError::LocalIo(e.to_string())
}
