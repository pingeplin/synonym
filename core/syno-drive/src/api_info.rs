//! Pinned API versions (spec 2611.0004 "固定版本"). `SYNO.API.Info` only confirms support; it never upgrades.

use std::collections::HashMap;

use drive_model::DriveError;

use crate::raw::ApiInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub api: &'static str,
    pub method: &'static str,
    pub version: u32,
}

const fn ep(api: &'static str, method: &'static str, version: u32) -> Endpoint {
    Endpoint { api, method, version }
}

pub(crate) const AUTH: &str = "SYNO.API.Auth";
pub(crate) const FILES: &str = "SYNO.SynologyDrive.Files";
pub(crate) const TEAM_FOLDERS: &str = "SYNO.SynologyDrive.TeamFolders";
const TASKS: &str = "SYNO.SynologyDrive.Tasks";

pub(crate) const API_INFO: Endpoint = ep("SYNO.API.Info", "query", 1);
pub(crate) const AUTH_LOGIN: Endpoint = ep(AUTH, "login", 6);
pub(crate) const AUTH_LOGOUT: Endpoint = ep(AUTH, "logout", 6);
pub(crate) const FILES_LIST: Endpoint = ep(FILES, "list", 2);
pub(crate) const FILES_GET: Endpoint = ep(FILES, "get", 3);
pub(crate) const FILES_DOWNLOAD: Endpoint = ep(FILES, "download", 2);
/// Must stay v2: v8 and later replace the temporary file instead of appending (large-upload.md §2).
pub(crate) const FILES_UPLOAD: Endpoint = ep(FILES, "upload", 2);
pub(crate) const FILES_CREATE: Endpoint = ep(FILES, "create", 2);
pub(crate) const FILES_UPDATE: Endpoint = ep(FILES, "update", 2);
pub(crate) const FILES_MOVE: Endpoint = ep(FILES, "move", 2);
pub(crate) const FILES_DELETE: Endpoint = ep(FILES, "delete", 2);
pub(crate) const TEAM_FOLDERS_LIST: Endpoint = ep(TEAM_FOLDERS, "list", 1);
pub(crate) const TASKS_GET: Endpoint = ep(TASKS, "get", 1);
/// Not pinned at `connect`: a NAS without it still syncs. Version 1 answers 103 (measured 2026-11-13).
pub(crate) const INFO_QUOTA: Endpoint = ep("SYNO.SynologyDrive.Info", "quota", 2);

const PINNED: [Endpoint; 12] = [
    AUTH_LOGIN,
    AUTH_LOGOUT,
    FILES_LIST,
    FILES_GET,
    FILES_DOWNLOAD,
    FILES_UPLOAD,
    FILES_CREATE,
    FILES_UPDATE,
    FILES_MOVE,
    FILES_DELETE,
    TEAM_FOLDERS_LIST,
    TASKS_GET,
];

const OPTIONAL: [Endpoint; 1] = [INFO_QUOTA];

/// CGI path of each pinned API, and of each optional API the NAS supports, as reported by `SYNO.API.Info`.
#[derive(Debug, Clone)]
pub(crate) struct ApiPaths(HashMap<&'static str, String>);

impl ApiPaths {
    pub fn path(&self, endpoint: Endpoint) -> &str {
        &self.0[endpoint.api]
    }

    /// `None` when the NAS does not list the API or not this version of it.
    pub fn optional_path(&self, endpoint: Endpoint) -> Option<&str> {
        self.0.get(endpoint.api).map(String::as_str)
    }
}

pub(crate) fn check_versions(info: &HashMap<String, ApiInfo>) -> Result<ApiPaths, DriveError> {
    let mut paths = HashMap::new();
    for endpoint in PINNED {
        let supported = info.get(endpoint.api);
        let (min, max) = supported.map_or((0, 0), |i| (i.min_version, i.max_version));
        if supported.is_none() || endpoint.version < min || endpoint.version > max {
            return Err(DriveError::UnsupportedVersion {
                api: endpoint.api.to_owned(),
                method: endpoint.method.to_owned(),
                required: endpoint.version,
                min,
                max,
            });
        }
        if let Some(i) = supported {
            paths.insert(endpoint.api, i.path.clone());
        }
    }
    for endpoint in OPTIONAL {
        let supported = info.get(endpoint.api).filter(|i| (i.min_version..=i.max_version).contains(&endpoint.version));
        if let Some(i) = supported {
            paths.insert(endpoint.api, i.path.clone());
        }
    }
    Ok(ApiPaths(paths))
}
