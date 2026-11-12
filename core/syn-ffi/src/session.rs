//! The Drive session that `Core` shares with the `Poller` and the prefetch: logs in on first use,
//! signs in with a one-time password, and replaces an expired session once.

use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use drive_model::{DriveError, DriveRead, DriveWrite, FileId, Item, View};
use secrecy::ExposeSecret;
use syno_drive::Credentials;

use crate::backend::{ConnectionState, Login};
use crate::error::Failure;
use crate::prefetch::Sessions;
use crate::{CoreError, SignInResult};

/// The current `DriveClient`, shared with the `Poller`.
struct ClientSlot<D>(RwLock<Option<Arc<D>>>);

impl<D> ClientSlot<D> {
    fn get(&self) -> Option<Arc<D>> {
        self.0.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn replace(&self, client: Option<Arc<D>>) -> Option<Arc<D>> {
        std::mem::replace(&mut *self.0.write().unwrap_or_else(|p| p.into_inner()), client)
    }
}

impl<D: Send + Sync> Sessions<D> for ClientSlot<D> {
    fn current(&self) -> Option<Arc<D>> {
        self.get()
    }
}

/// Lets the `Poller`, which owns its `DriveRead`, use whatever client the `SessionKeeper` holds now.
pub(crate) struct CurrentClient<D>(Arc<ClientSlot<D>>);

impl<D> CurrentClient<D> {
    /// No client means the session was dropped; `SessionKeeper` answers that with its one re-login.
    fn client(&self) -> Result<Arc<D>, DriveError> {
        self.0.get().ok_or(DriveError::SessionExpired)
    }
}

#[async_trait]
impl<D: DriveRead + 'static> DriveRead for CurrentClient<D> {
    async fn list_views(&self) -> Result<Vec<View>, DriveError> {
        self.client()?.list_views().await
    }

    async fn list(&self, folder: &FileId) -> Result<Vec<Item>, DriveError> {
        self.client()?.list(folder).await
    }

    async fn get(&self, id: &FileId) -> Result<Item, DriveError> {
        self.client()?.get(id).await
    }
}

pub(crate) struct SessionKeeper<D> {
    slot: Arc<ClientSlot<D>>,
    credentials: Mutex<Option<Credentials>>,
    login_lock: tokio::sync::Mutex<()>,
    login: Arc<dyn Login<D>>,
    connection: Arc<dyn ConnectionState>,
}

impl<D: DriveWrite + 'static> SessionKeeper<D> {
    pub(crate) fn new(
        credentials: Option<Credentials>,
        login: Arc<dyn Login<D>>,
        connection: Arc<dyn ConnectionState>,
    ) -> Self {
        SessionKeeper {
            slot: Arc::new(ClientSlot(RwLock::new(None))),
            credentials: Mutex::new(credentials),
            login_lock: tokio::sync::Mutex::new(()),
            login,
            connection,
        }
    }

    /// The `DriveRead` for the `Poller`: always the session this keeper holds now.
    pub(crate) fn current_client(&self) -> CurrentClient<D> {
        CurrentClient(self.slot.clone())
    }

    pub(crate) fn sessions(&self) -> Arc<dyn Sessions<D>> {
        self.slot.clone()
    }

    pub(crate) async fn sign_in(&self, otp: Option<String>) -> Result<SignInResult, CoreError> {
        let credentials = self.credentials()?;
        let _guard = self.login_lock.lock().await;
        self.slot.replace(None);
        let (client, device) = self.login.login(&credentials, otp).await.map_err(|e| self.core_error(e.into()))?;
        self.slot.replace(Some(Arc::new(client)));
        if let Some(device) = &device
            && let Some(stored) = self.credentials.lock().unwrap_or_else(|p| p.into_inner()).as_mut()
        {
            stored.device = Some(device.clone());
        }
        Ok(SignInResult {
            device_name: device.as_ref().map(|d| d.device_name.clone()),
            did: device.as_ref().map(|d| d.did.expose_secret().to_owned()),
        })
    }

    pub(crate) fn take(&self) -> Option<Arc<D>> {
        self.slot.replace(None)
    }

    pub(crate) async fn logout(&self, client: Arc<D>) {
        self.login.logout(client).await;
    }

    fn credentials(&self) -> Result<Credentials, CoreError> {
        self.credentials.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or(CoreError::NotAuthenticated)
    }

    fn core_error(&self, failure: Failure) -> CoreError {
        failure.into_core(self.connection.last_error().as_ref())
    }

    async fn client(&self) -> Result<Arc<D>, CoreError> {
        if let Some(client) = self.slot.get() {
            return Ok(client);
        }
        let _guard = self.login_lock.lock().await;
        if let Some(client) = self.slot.get() {
            return Ok(client);
        }
        self.connect().await
    }

    /// Replaces `stale` with a new session, unless another call already did.
    async fn relogin(&self, stale: &Arc<D>) -> Result<Arc<D>, CoreError> {
        let _guard = self.login_lock.lock().await;
        if let Some(client) = self.slot.get().filter(|c| !Arc::ptr_eq(c, stale)) {
            return Ok(client);
        }
        self.slot.replace(None);
        self.connect().await
    }

    async fn connect(&self) -> Result<Arc<D>, CoreError> {
        let credentials = self.credentials()?;
        let (client, _) = self.login.login(&credentials, None).await.map_err(|e| self.core_error(e.into()))?;
        let client = Arc::new(client);
        self.slot.replace(Some(client.clone()));
        Ok(client)
    }

    /// Runs `op` with the session, logging in first when there is none. `syno-drive` already
    /// re-logs in once inside a session; a `SessionExpired` here means that failed too, so the whole
    /// session is replaced once and `op` runs once more.
    pub(crate) async fn with_client<'a, T, F, Fut>(&'a self, op: F) -> Result<T, CoreError>
    where
        F: Fn(Arc<D>) -> Fut,
        Fut: Future<Output = Result<T, Failure>> + 'a,
    {
        let client = self.client().await?;
        match op(client.clone()).await {
            Err(f) if f.is_session_expired() => {
                let fresh = self.relogin(&client).await?;
                match op(fresh).await {
                    Err(f) if f.is_session_expired() => Err(CoreError::NotAuthenticated),
                    result => result.map_err(|f| self.core_error(f)),
                }
            }
            result => result.map_err(|f| self.core_error(f)),
        }
    }
}
