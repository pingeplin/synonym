use drive_model::DriveError;

use crate::api_info::{Endpoint, FILES, TEAM_FOLDERS};
use crate::raw::RawError;

/// DSM common codes for an expired session, never observed [ASSUMPTION].
const DSM_SESSION_EXPIRED: [i64; 3] = [106, 107, 119];
/// Measured for a logged-out session (live-probe-2026-11-09.md §7.3b), replacing design premise #9.
/// 1002 is also returned without any session, so it is not specific to expiry.
const FILES_LOGGED_OUT: i64 = 1002;
const TEAM_FOLDERS_LOGGED_OUT: i64 = 105;

/// One row: this code from this API means this error, for every method of the API.
type ErrorTable = [(&'static str, i64, DriveError)];

/// Every measured `(api, code)` (spec 2611.0004 "`(api, code)` 對應表"; measured values in
/// docs/research/nas-error-codes.md). `PermissionDenied` has no row: the NAS answers a write
/// without permission with 1002, the same code as a logged-out session. Do not guess a code;
/// `syn-ffi` decides from the folder's capabilities (spec 2611.0006).
const MEASURED: &ErrorTable = &[
    (FILES, 1003, DriveError::NotFound),
    (FILES, 1016, DriveError::QuotaExceeded),
    (FILES, 1032, DriveError::IllegalName),
    (FILES, 1035, DriveError::IllegalName),
    (FILES, 1054, DriveError::UploadLocked),
];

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

/// The one place that gives a NAS error code its meaning.
pub(crate) fn api_error(endpoint: Endpoint, code: i64) -> DriveError {
    classify(MEASURED, endpoint, code)
}

fn classify(table: &ErrorTable, endpoint: Endpoint, code: i64) -> DriveError {
    table
        .iter()
        .find(|(api, known, _)| *api == endpoint.api && *known == code)
        .map(|(_, _, error)| error.clone())
        .unwrap_or_else(|| DriveError::Api { code, api: endpoint.api.to_owned(), method: endpoint.method.to_owned() })
}

/// DSM Login Web API Guide [L]; none of these codes is measured yet ("Live two-factor sign-in flow", "Live wrong password error code" not run).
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

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTHETIC: &str = "TEST.Synthetic";
    const SYNTHETIC_CALL: Endpoint = Endpoint { api: SYNTHETIC, method: "call", version: 1 };
    const INJECTED: &ErrorTable = &[
        (SYNTHETIC, 1, DriveError::QuotaExceeded),
        (SYNTHETIC, 2, DriveError::IllegalName),
        (SYNTHETIC, 3, DriveError::PermissionDenied),
    ];

    fn unclassified(endpoint: Endpoint, code: i64) -> DriveError {
        DriveError::Api { code, api: endpoint.api.into(), method: endpoint.method.into() }
    }

    #[test]
    fn an_injected_row_gives_each_class_that_has_no_measured_code() {
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 1), DriveError::QuotaExceeded);
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 2), DriveError::IllegalName);
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 3), DriveError::PermissionDenied);
    }

    #[test]
    fn a_row_matches_only_its_own_api_and_code() {
        let files_list = Endpoint { api: FILES, method: "list", version: 2 };

        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 4), unclassified(SYNTHETIC_CALL, 4));
        assert_eq!(classify(INJECTED, files_list, 1), unclassified(files_list, 1));
    }

    #[test]
    fn measured_quota_and_name_codes_of_files() {
        let upload = Endpoint { api: FILES, method: "upload", version: 2 };
        let create = Endpoint { api: FILES, method: "create", version: 2 };

        assert_eq!(api_error(upload, 1016), DriveError::QuotaExceeded);
        assert_eq!(api_error(create, 1032), DriveError::IllegalName);
        assert_eq!(api_error(upload, 1035), DriveError::IllegalName);
        assert_eq!(api_error(create, 1002), unclassified(create, 1002));
        assert_eq!(api_error(SYNTHETIC_CALL, 1016), unclassified(SYNTHETIC_CALL, 1016));
    }

    #[test]
    fn the_measured_table_does_not_know_the_injected_rows() {
        for code in [1, 2, 3] {
            assert_eq!(api_error(SYNTHETIC_CALL, code), unclassified(SYNTHETIC_CALL, code));
        }
    }
}
