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

/// Every measured `(api, code)` (spec 2611.0004 "`(api, code)` 對應表"). `QuotaExceeded`,
/// `IllegalName` and `PermissionDenied` have no row: their codes are not measured. Do not guess one.
const MEASURED: &ErrorTable = &[(FILES, 1003, DriveError::NotFound), (FILES, 1054, DriveError::UploadLocked)];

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
    fn s56_an_injected_row_gives_each_class_that_has_no_measured_code() {
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 1), DriveError::QuotaExceeded);
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 2), DriveError::IllegalName);
        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 3), DriveError::PermissionDenied);
    }

    #[test]
    fn s56_a_row_matches_only_its_own_api_and_code() {
        let files_list = Endpoint { api: FILES, method: "list", version: 2 };

        assert_eq!(classify(INJECTED, SYNTHETIC_CALL, 4), unclassified(SYNTHETIC_CALL, 4));
        assert_eq!(classify(INJECTED, files_list, 1), unclassified(files_list, 1));
    }

    #[test]
    fn s56_the_measured_table_does_not_know_the_injected_rows() {
        for code in [1, 2, 3] {
            assert_eq!(api_error(SYNTHETIC_CALL, code), unclassified(SYNTHETIC_CALL, code));
        }
    }
}
