use std::future::Future;
use std::sync::{Arc, RwLock};

use drive_model::DriveError;
use secrecy::{ExposeSecret, SecretString};
use serde_json::Value;

use crate::api_info::{API_INFO, AUTH_LOGIN, AUTH_LOGOUT, ApiPaths, Endpoint, check_versions};
use crate::error::{from_raw, is_session_expired, login_error, still_expired, unexpected};
use crate::raw::{self, RawError, Target, Tokens};
use crate::transport::{Channels, Transport};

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

#[derive(Clone, Copy)]
pub(crate) enum Channel {
    Control,
    Transfer,
}

impl Channel {
    fn client(self, channels: &Channels) -> &reqwest::Client {
        match self {
            Channel::Control => &channels.control,
            Channel::Transfer => &channels.transfer,
        }
    }
}

pub(crate) fn target<'a>(channels: &'a Channels, channel: Channel, path: &'a str, tokens: &'a Tokens) -> Target<'a> {
    Target { client: channel.client(channels), base_url: &channels.base_url, path, tokens }
}

/// What to do when a session-expired code is answered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnExpiry {
    /// Log in again once and resend once.
    Resend,
    /// Log in again once, then return the original error without resending (upload data requests:
    /// the NAS appends blindly, so the caller queries again instead).
    ReloginOnly,
    /// Return the original error; the caller already used its one re-login.
    Fail,
}

struct Current {
    generation: u64,
    tokens: Arc<Tokens>,
}

pub struct Session {
    transport: Arc<dyn Transport>,
    credentials: Credentials,
    paths: ApiPaths,
    current: RwLock<Current>,
    relogin: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("account", &self.credentials.account).finish_non_exhaustive()
    }
}

impl Session {
    /// Confirms the pinned API versions with `SYNO.API.Info`, then logs in.
    /// Returns a new `DeviceToken` when `otp` is given.
    pub async fn connect(
        t: Arc<dyn Transport>,
        cred: Credentials,
        otp: Option<String>,
    ) -> Result<(Session, Option<DeviceToken>), DriveError> {
        let channels = t.current().await?;
        let info = reported(&*t, raw::api_info(&channels.control, &channels.base_url).await)
            .map_err(|e| from_raw(API_INFO, e))?;
        let paths = check_versions(&info)?;
        let (tokens, did) = login(&*t, &paths, &cred, otp.as_deref()).await?;
        let device = match (otp, did) {
            (Some(_), Some(did)) => Some(DeviceToken { device_name: device_name(&cred), did }),
            (Some(_), None) => return Err(unexpected(AUTH_LOGIN, "no did after an OTP login")),
            (None, _) => None,
        };
        let session = Session {
            transport: t,
            credentials: cred,
            paths,
            current: RwLock::new(Current { generation: 0, tokens: Arc::new(tokens) }),
            relogin: tokio::sync::Mutex::new(()),
        };
        Ok((session, device))
    }

    pub async fn logout(self) -> Result<(), DriveError> {
        self.control(AUTH_LOGOUT, &[("session", "SynologyDrive".to_owned())]).await.map(|_| ())
    }

    pub(crate) fn paths(&self) -> &ApiPaths {
        &self.paths
    }

    /// A control request (`raw::call`) with session handling.
    pub(crate) async fn control(&self, endpoint: Endpoint, params: &[(&str, String)]) -> Result<Value, DriveError> {
        let path = self.paths.path(endpoint);
        self.send(endpoint, Channel::Control, OnExpiry::Resend, |channels, tokens| async move {
            let target = target(&channels, Channel::Control, path, &tokens);
            raw::call(target, endpoint.api, endpoint.method, endpoint.version, params).await
        })
        .await
    }

    /// Runs `op` with the current address and tokens. Only the control channel reports to the
    /// `Transport`. A session-expired code triggers one shared re-login and at most one resend;
    /// if the code comes back, the original error is returned (`still_expired`).
    pub(crate) async fn send<T, F, Fut>(
        &self,
        endpoint: Endpoint,
        channel: Channel,
        on_expiry: OnExpiry,
        op: F,
    ) -> Result<T, DriveError>
    where
        F: Fn(Channels, Arc<Tokens>) -> Fut,
        Fut: Future<Output = Result<T, RawError>>,
    {
        let mut relogged = false;
        loop {
            let channels = self.transport.current().await?;
            let (generation, tokens) = self.tokens();
            let result = op(channels, tokens).await;
            let result = match channel {
                Channel::Control => reported(&*self.transport, result),
                Channel::Transfer => result,
            };
            match result {
                Err(RawError::Api { code }) if is_session_expired(endpoint, code) => {
                    if relogged || on_expiry == OnExpiry::Fail {
                        return Err(still_expired(endpoint, code));
                    }
                    self.relogin(generation).await?;
                    relogged = true;
                    if on_expiry == OnExpiry::ReloginOnly {
                        return Err(still_expired(endpoint, code));
                    }
                }
                other => return other.map_err(|e| from_raw(endpoint, e)),
            }
        }
    }

    fn tokens(&self) -> (u64, Arc<Tokens>) {
        let current = self.current.read().expect("session lock");
        (current.generation, current.tokens.clone())
    }

    async fn relogin(&self, seen_generation: u64) -> Result<(), DriveError> {
        let _single_flight = self.relogin.lock().await;
        if self.tokens().0 != seen_generation {
            return Ok(());
        }
        tracing::debug!("session expired; logging in again");
        let (tokens, _) = login(&*self.transport, &self.paths, &self.credentials, None).await?;
        let mut current = self.current.write().expect("session lock");
        current.generation += 1;
        current.tokens = Arc::new(tokens);
        Ok(())
    }
}

fn reported<T>(t: &dyn Transport, result: Result<T, RawError>) -> Result<T, RawError> {
    match &result {
        Err(RawError::Network(_)) => t.report_failure(),
        _ => t.report_success(),
    }
    result
}

fn device_name(cred: &Credentials) -> String {
    cred.device.as_ref().map_or_else(|| DEFAULT_DEVICE_NAME.to_owned(), |d| d.device_name.clone())
}

async fn login(
    t: &dyn Transport,
    paths: &ApiPaths,
    cred: &Credentials,
    otp: Option<&str>,
) -> Result<(Tokens, Option<SecretString>), DriveError> {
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
    let name = device_name(cred);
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
    Ok((tokens, secret("did")))
}
