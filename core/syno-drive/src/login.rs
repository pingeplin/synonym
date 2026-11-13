use drive_model::DriveError;
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;

use crate::api_info::{AUTH_LOGIN, ApiPaths};
use crate::error::{from_raw, login_error, unexpected};
use crate::raw::{self, RawError, Tokens};
use crate::transport::{Transport, reported};

/// `device_name` sent with `enable_device_token=yes` when the caller has no `DeviceToken` yet.
pub const DEFAULT_DEVICE_NAME: &str = "Synonym";

#[derive(Debug, Clone)]
pub struct DeviceToken {
    pub device_name: String,
    pub did: SecretString,
}

#[derive(Debug, Clone)]
pub struct Credentials {
    pub account: String,
    pub password: SecretString,
    pub device: Option<DeviceToken>,
}

/// Returns a new `DeviceToken` when `otp` is given.
pub(crate) async fn login(
    t: &dyn Transport,
    paths: &ApiPaths,
    cred: &Credentials,
    otp: Option<&str>,
) -> Result<(Tokens, Option<DeviceToken>), DriveError> {
    let version = AUTH_LOGIN.version.to_string();
    let mut form: Vec<(&str, &str)> = vec![
        ("api", AUTH_LOGIN.api),
        ("version", &version),
        ("method", AUTH_LOGIN.method),
        ("account", &cred.account),
        ("passwd", cred.password.expose_secret()),
        ("session", "SynologyDrive"),
        ("format", "sid"),
        ("enable_syno_token", "yes"),
    ];
    let name = cred.device.as_ref().map_or_else(|| DEFAULT_DEVICE_NAME.to_owned(), |d| d.device_name.clone());
    match (otp, &cred.device) {
        (Some(code), _) => {
            form.extend([("otp_code", code), ("enable_device_token", "yes"), ("device_name", &name)]);
        }
        (None, Some(device)) => {
            form.extend([("device_name", device.device_name.as_str()), ("device_id", device.did.expose_secret())]);
        }
        (None, None) => {}
    }
    let channels = t.current().await?;
    let data = reported(t, raw::post_form(&channels.control, &channels.base_url, paths.path(AUTH_LOGIN), &form).await)
        .map_err(|e| match e {
            RawError::Api { code } => login_error(AUTH_LOGIN, code),
            other => from_raw(AUTH_LOGIN, other),
        })?;
    let secret = |key: &str| {
        data.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()).map(|v| SecretString::from(v.to_owned()))
    };
    let tokens = Tokens {
        sid: secret("sid").ok_or_else(|| unexpected(AUTH_LOGIN, "no sid"))?,
        synotoken: secret("synotoken").ok_or_else(|| unexpected(AUTH_LOGIN, "no synotoken"))?,
    };
    let device = match (otp, secret("did")) {
        (Some(_), Some(did)) => Some(DeviceToken { device_name: name, did }),
        (Some(_), None) => return Err(unexpected(AUTH_LOGIN, "no did after an OTP login")),
        (None, _) => None,
    };
    Ok((tokens, device))
}
