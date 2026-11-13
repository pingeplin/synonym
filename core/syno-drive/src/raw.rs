//! Raw request layer: request shapes measured in docs/research/drive-api.md and large-upload.md.
//! Responses stay as `serde_json::Value`; typed decoding lives in the modules above this one.

use std::collections::HashMap;

use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawError {
    /// No HTTP response: connect, timeout, TLS or a broken body.
    Network(String),
    /// An HTTP response that is not a DSM JSON envelope.
    Malformed(String),
    /// DSM envelope with `success: false`.
    Api { code: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiInfo {
    pub path: String,
    pub min_version: u32,
    pub max_version: u32,
}

pub struct Tokens {
    pub sid: SecretString,
    pub synotoken: SecretString,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tokens { .. }")
    }
}

pub fn json_string(value: &str) -> String {
    Value::String(value.to_owned()).to_string()
}

fn webapi_url(base: &Url, path: &str) -> Result<Url, RawError> {
    base.join(&format!("webapi/{path}")).map_err(|e| RawError::Malformed(format!("bad base url: {e}")))
}

fn network(e: reqwest::Error) -> RawError {
    RawError::Network(e.without_url().to_string())
}

fn unwrap_envelope(body: &[u8]) -> Result<Value, RawError> {
    let envelope: Value = serde_json::from_slice(body).map_err(|e| RawError::Malformed(format!("not JSON: {e}")))?;
    match envelope.get("success").and_then(Value::as_bool) {
        Some(true) => Ok(envelope.get("data").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let code = envelope
                .pointer("/error/code")
                .and_then(Value::as_i64)
                .ok_or_else(|| RawError::Malformed("error without code".into()))?;
            Err(RawError::Api { code })
        }
        None => Err(RawError::Malformed("no success field".into())),
    }
}

async fn read_envelope(response: reqwest::Response) -> Result<Value, RawError> {
    let body = response.bytes().await.map_err(network)?;
    unwrap_envelope(&body)
}

/// `GET webapi/query.cgi?api=SYNO.API.Info&version=1&method=query&query=all`.
pub async fn api_info(client: &reqwest::Client, base: &Url) -> Result<HashMap<String, ApiInfo>, RawError> {
    let response = client
        .get(webapi_url(base, "query.cgi")?)
        .query(&[("api", "SYNO.API.Info"), ("version", "1"), ("method", "query"), ("query", "all")])
        .send()
        .await
        .map_err(network)?;
    let data = read_envelope(response).await?;
    let table = data.as_object().ok_or_else(|| RawError::Malformed("SYNO.API.Info data is not an object".into()))?;
    Ok(table
        .iter()
        .filter_map(|(name, entry)| {
            Some((
                name.clone(),
                ApiInfo {
                    path: entry.get("path")?.as_str()?.to_owned(),
                    min_version: u32::try_from(entry.get("minVersion")?.as_u64()?).ok()?,
                    max_version: u32::try_from(entry.get("maxVersion")?.as_u64()?).ok()?,
                },
            ))
        })
        .collect())
}

/// `POST` to the auth path; every field (including the password) travels in the form body.
pub async fn post_form(
    client: &reqwest::Client,
    base: &Url,
    path: &str,
    form: &[(&str, &str)],
) -> Result<Value, RawError> {
    let response = client.post(webapi_url(base, path)?).form(form).send().await.map_err(network)?;
    read_envelope(response).await
}

/// Where an authenticated request goes: the client of one channel, the base URL, the CGI path, the tokens.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub client: &'a reqwest::Client,
    pub base_url: &'a Url,
    pub path: &'a str,
    pub tokens: &'a Tokens,
}

/// A control request: `api`, `method`, `version`, `_sid` in the query string, the
/// already-encoded `params` in a form body, `X-SYNO-TOKEN` as a header.
pub async fn call(
    t: Target<'_>,
    api: &str,
    method: &str,
    version: u32,
    params: &[(&str, String)],
) -> Result<Value, RawError> {
    let Target { client, base_url: base, path, tokens } = t;
    let version = version.to_string();
    let response = client
        .post(webapi_url(base, path)?)
        .query(&[("api", api), ("method", method), ("version", version.as_str()), ("_sid", tokens.sid.expose_secret())])
        .header("X-SYNO-TOKEN", tokens.synotoken.expose_secret())
        .form(params)
        .send()
        .await
        .map_err(network)?;
    read_envelope(response).await
}

/// A control request without parameters, as a `GET` without a body. `SYNO.SynologyDrive.Info`
/// answers 101 to the `POST` of `call` with an empty form body (measured 2026-11-13).
pub async fn call_get(t: Target<'_>, api: &str, method: &str, version: u32) -> Result<Value, RawError> {
    let Target { client, base_url: base, path, tokens } = t;
    let version = version.to_string();
    let response = client
        .get(webapi_url(base, path)?)
        .query(&[("api", api), ("method", method), ("version", version.as_str()), ("_sid", tokens.sid.expose_secret())])
        .header("X-SYNO-TOKEN", tokens.synotoken.expose_secret())
        .send()
        .await
        .map_err(network)?;
    read_envelope(response).await
}

/// `Files download` v2 for `files=["<item_path>"]`, optionally from byte `from` (large-upload.md, live-probe §3).
pub async fn download(
    t: Target<'_>,
    item_path: &str,
    version: u32,
    from: Option<u64>,
) -> Result<reqwest::Response, RawError> {
    let Target { client, base_url: base, path, tokens } = t;
    let files = Value::Array(vec![Value::String(item_path.to_owned())]).to_string();
    let version = version.to_string();
    let mut request = client
        .get(webapi_url(base, path)?)
        .query(&[
            ("api", "SYNO.SynologyDrive.Files"),
            ("method", "download"),
            ("version", version.as_str()),
            ("files", files.as_str()),
            ("force_download", "true"),
            ("_sid", tokens.sid.expose_secret()),
        ])
        .header("X-SYNO-TOKEN", tokens.synotoken.expose_secret());
    if let Some(from) = from {
        request = request.header(reqwest::header::RANGE, format!("bytes={from}-"));
    }
    let response = request.send().await.map_err(network)?;
    let is_json = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if is_json {
        read_envelope(response).await?;
        return Err(RawError::Malformed("download returned JSON instead of content".into()));
    }
    Ok(response)
}

/// One `SLICEUPLOAD` request (large-upload.md §1, §3.3). An empty `body` is the size query.
pub struct SliceRequest<'a> {
    pub target_path: &'a str,
    pub tmp_id: &'a str,
    pub modified_time: i64,
    pub chunk_end: bool,
}

pub async fn slice_upload(
    t: Target<'_>,
    version: u32,
    request: &SliceRequest<'_>,
    body: reqwest::Body,
    length: u64,
) -> Result<Value, RawError> {
    let Target { client, base_url: base, path, tokens } = t;
    let version = version.to_string();
    let modified_time = request.modified_time.to_string();
    let file = reqwest::multipart::Part::stream_with_length(body, length)
        .file_name("blob")
        .mime_str("application/octet-stream")
        .map_err(network)?;
    let form = reqwest::multipart::Form::new()
        .text("path", request.target_path.to_owned())
        .text("type", "file")
        .text("conflict_action", "version")
        .part("file", file);
    let response = client
        .post(webapi_url(base, path)?)
        .query(&[
            ("api", "SYNO.SynologyDrive.Files"),
            ("method", "upload"),
            ("version", version.as_str()),
            ("_sid", tokens.sid.expose_secret()),
            ("modified_time", modified_time.as_str()),
        ])
        .header("X-SYNO-TOKEN", tokens.synotoken.expose_secret())
        .header("X-TMP-FILE", request.tmp_id)
        .header("X-TYPE-NAME", "SLICEUPLOAD")
        .header("X-FILE-CHUNK-END", if request.chunk_end { "true" } else { "false" })
        .multipart(form)
        .send()
        .await
        .map_err(network)?;
    read_envelope(response).await
}
