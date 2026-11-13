use std::future::Future;
use std::sync::{Arc, RwLock};

use drive_model::{DriveError, ExpiryDoubt};
use serde_json::Value;

use crate::api_info::{API_INFO, AUTH_LOGOUT, ApiPaths, Endpoint, check_versions};
use crate::error::{from_raw, is_session_expired, still_expired};
use crate::files;
use crate::login::{Credentials, DeviceToken, login};
use crate::raw::{self, RawError, Target, Tokens};
use crate::transport::{Channels, Transport, reported};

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
#[derive(Clone, Copy)]
pub(crate) enum OnExpiry<'a> {
    /// Log in again once. `send` then resends once; `send_once` never resends.
    Relogin,
    /// Read the doubt's witness first. An explained code is returned as with `Fail`; any other
    /// outcome continues as with `Relogin` (spec 2611.0004 "重新登入之前先問").
    Ask(&'a dyn ExpiryDoubt),
    /// Return the original error; the caller already used its one re-login.
    Fail,
}

impl<'a> OnExpiry<'a> {
    pub(crate) fn asking(doubt: Option<&'a dyn ExpiryDoubt>) -> Self {
        doubt.map_or(OnExpiry::Relogin, OnExpiry::Ask)
    }
}

/// Why `send_once` has no answer.
pub(crate) enum Unsent {
    /// A session-expired code made the session log in again; the request was not resent.
    LoggedInAgain,
    Final(DriveError),
}

/// A session-expired code, with the token generation that was sent.
struct Expired {
    generation: u64,
    code: i64,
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
        let (tokens, device) = login(&*t, &paths, &cred, otp.as_deref()).await?;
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
        self.control_on(endpoint, params, OnExpiry::Relogin).await
    }

    /// `control` with a chosen answer to a session-expired code.
    pub(crate) async fn control_on(
        &self,
        endpoint: Endpoint,
        params: &[(&str, String)],
        on_expiry: OnExpiry<'_>,
    ) -> Result<Value, DriveError> {
        let path = self.paths.path(endpoint);
        self.send(endpoint, Channel::Control, on_expiry, |channels, tokens| async move {
            let target = target(&channels, Channel::Control, path, &tokens);
            raw::call(target, endpoint.api, endpoint.method, endpoint.version, params).await
        })
        .await
    }

    /// A control request without parameters, sent as a `GET` (`raw::call_get`), with session handling.
    pub(crate) async fn control_get(&self, endpoint: Endpoint, path: &str) -> Result<Value, DriveError> {
        self.send(endpoint, Channel::Control, OnExpiry::Relogin, |channels, tokens| async move {
            let target = target(&channels, Channel::Control, path, &tokens);
            raw::call_get(target, endpoint.api, endpoint.method, endpoint.version).await
        })
        .await
    }

    /// Runs `op` with the current address and tokens. Only the control channel reports to the
    /// `Transport`. A session-expired code triggers one shared re-login and at most one resend,
    /// unless `on_expiry` stops it; if the code comes back, the original error is returned
    /// (`still_expired`).
    pub(crate) async fn send<T, F, Fut>(
        &self,
        endpoint: Endpoint,
        channel: Channel,
        on_expiry: OnExpiry<'_>,
        op: F,
    ) -> Result<T, DriveError>
    where
        F: Fn(Channels, Arc<Tokens>) -> Fut,
        Fut: Future<Output = Result<T, RawError>>,
    {
        let expired = match self.attempt(endpoint, channel, &op).await? {
            Ok(value) => return Ok(value),
            Err(expired) => expired,
        };
        if self.stops_at_expiry(on_expiry).await {
            return Err(still_expired(endpoint, expired.code));
        }
        self.relogin(expired.generation).await?;
        self.attempt(endpoint, channel, op).await?.map_err(|again| still_expired(endpoint, again.code))
    }

    /// Runs `op` exactly once, for a request that must never be resent (upload data: the NAS
    /// appends blindly, so the caller queries again instead). On a session-expired code it either
    /// stops with the original error (`still_expired`) or logs in again once (`LoggedInAgain`).
    pub(crate) async fn send_once<T, F, Fut>(
        &self,
        endpoint: Endpoint,
        channel: Channel,
        on_expiry: OnExpiry<'_>,
        op: F,
    ) -> Result<T, Unsent>
    where
        F: FnOnce(Channels, Arc<Tokens>) -> Fut,
        Fut: Future<Output = Result<T, RawError>>,
    {
        let expired = match self.attempt(endpoint, channel, op).await.map_err(Unsent::Final)? {
            Ok(value) => return Ok(value),
            Err(expired) => expired,
        };
        if self.stops_at_expiry(on_expiry).await {
            return Err(Unsent::Final(still_expired(endpoint, expired.code)));
        }
        self.relogin(expired.generation).await.map_err(Unsent::Final)?;
        Err(Unsent::LoggedInAgain)
    }

    /// Whether a session-expired code ends the request without a re-login.
    async fn stops_at_expiry(&self, on_expiry: OnExpiry<'_>) -> bool {
        match on_expiry {
            OnExpiry::Relogin => false,
            OnExpiry::Ask(doubt) => files::explained(self, doubt).await,
            OnExpiry::Fail => true,
        }
    }

    /// One run of `op`. A session-expired code is returned as `Expired` for the caller to handle;
    /// every other answer is final.
    async fn attempt<T, F, Fut>(
        &self,
        endpoint: Endpoint,
        channel: Channel,
        op: F,
    ) -> Result<Result<T, Expired>, DriveError>
    where
        F: FnOnce(Channels, Arc<Tokens>) -> Fut,
        Fut: Future<Output = Result<T, RawError>>,
    {
        let channels = self.transport.current().await?;
        let (generation, tokens) = self.tokens();
        let result = op(channels, tokens).await;
        let result = match channel {
            Channel::Control => reported(&*self.transport, result),
            Channel::Transfer => result,
        };
        match result {
            Err(RawError::Api { code }) if is_session_expired(endpoint, code) => Ok(Err(Expired { generation, code })),
            other => other.map(Ok).map_err(|e| from_raw(endpoint, e)),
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
