//! Resumable upload: `Files upload` v2 + `SLICEUPLOAD` (large-upload.md §1, §3.3, §3.4).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use drive_model::{DriveError, Item, Progress, UploadJournal, UploadKey, UploadRequest};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::api_info::FILES_UPLOAD;
use crate::auth::{Channel, OnExpiry};
use crate::client::DriveClient;
use crate::error::{UPLOAD_LOCKED, is_session_expired, local_io, unexpected};
use crate::files::{self, child_path};
use crate::raw::{self, SliceRequest, Target};

const READ_BUFFER: usize = 64 * 1024;

#[derive(Deserialize)]
struct SliceState {
    tmp_newly_created: bool,
    uploaded_size: u64,
}

/// What this `DriveClient` measured for one upload.
#[derive(Debug, Clone, Default)]
pub(crate) struct UploadStats {
    /// Bytes per second of the last completed data request.
    speed: Option<f64>,
    /// `uploaded_size` of the last answer, for `tmp_id`.
    confirmed: Option<(String, u64)>,
}

struct Attempt<'a> {
    req: &'a UploadRequest,
    key: UploadKey,
    target: String,
    tmp_id: String,
    tmp_from_journal: bool,
    sent_data: bool,
    lost_final_checked: bool,
    lock: Option<LockWait>,
    reauthenticated: bool,
}

struct LockWait {
    since: Instant,
    queries: usize,
}

enum Step {
    Continue,
    Finished(Item),
}

fn new_tmp_id() -> String {
    let bytes: [u8; 16] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The original error of a data request that met an expired session and caused the re-login.
fn is_expiry(e: &DriveError) -> bool {
    match e {
        DriveError::SessionExpired => true,
        DriveError::Api { code, .. } => is_session_expired(FILES_UPLOAD, *code),
        _ => false,
    }
}

fn journal_error(e: DriveError) -> DriveError {
    match e {
        DriveError::Journal(_) => e,
        other => DriveError::Journal(other.to_string()),
    }
}

impl DriveClient {
    pub(crate) async fn upload_impl(
        &self,
        req: UploadRequest,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
    ) -> Result<Item, DriveError> {
        let size = tokio::fs::metadata(&req.local_path).await.map_err(local_io)?.len();
        let key =
            UploadKey { parent: req.parent.clone(), name: req.name.clone(), size, modified_time: req.modified_time };
        let (tmp_id, tmp_from_journal) = match journal.load(&key).map_err(journal_error)? {
            Some(tmp_id) => (tmp_id, true),
            None => {
                let tmp_id = new_tmp_id();
                journal.save(&key, &tmp_id).map_err(journal_error)?;
                (tmp_id, false)
            }
        };
        let mut attempt = Attempt {
            req: &req,
            target: child_path(&req.parent, &req.name),
            key,
            tmp_id,
            tmp_from_journal,
            sent_data: false,
            lost_final_checked: false,
            lock: None,
            reauthenticated: false,
        };
        loop {
            if let Step::Finished(item) = self.upload_step(&mut attempt, journal, progress).await? {
                journal.remove(&attempt.key).map_err(journal_error)?;
                self.uploads.lock().expect("upload stats lock").remove(&attempt.key);
                progress.update(size, size);
                return Ok(item);
            }
        }
    }

    /// One query, then at most one data request.
    async fn upload_step(
        &self,
        a: &mut Attempt<'_>,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
    ) -> Result<Step, DriveError> {
        let state = match self.query(a).await {
            Err(DriveError::Api { code: UPLOAD_LOCKED, .. }) => return self.on_locked(a, journal, progress).await,
            other => other?,
        };
        a.lock = None;
        self.remember_confirmed(&a.key, &a.tmp_id, state.uploaded_size);

        if state.tmp_newly_created
            && state.uploaded_size == 0
            && (a.tmp_from_journal || a.sent_data)
            && !a.lost_final_checked
        {
            a.lost_final_checked = true;
            return self.check_lost_final(a, journal).await;
        }
        let offset = state.uploaded_size;
        if offset > a.key.size {
            tracing::warn!(offset, size = a.key.size, "temporary file is larger than the local file; starting over");
            self.restart(a, journal)?;
            return Ok(Step::Continue);
        }
        if progress.is_cancelled() {
            return Err(DriveError::Cancelled);
        }
        let length = self.cfg.chunk_size.min(a.key.size - offset);
        let chunk_end = offset + length == a.key.size;
        let started = self.clock.now();
        let sent = self.send_data(a, offset, length, chunk_end, progress).await;
        a.sent_data = true;
        match sent {
            Ok(value) => {
                self.remember_speed(&a.key, length, self.clock.now().duration_since(started));
                if chunk_end {
                    return files::decode_item(FILES_UPLOAD, value).map(Step::Finished);
                }
                let state: SliceState = serde_json::from_value(value).map_err(|e| unexpected(FILES_UPLOAD, e))?;
                self.remember_confirmed(&a.key, &a.tmp_id, state.uploaded_size);
            }
            Err(DriveError::Api { code: UPLOAD_LOCKED, .. }) => return self.on_locked(a, journal, progress).await,
            Err(e) if !a.reauthenticated && is_expiry(&e) => a.reauthenticated = true,
            Err(e) => return Err(e),
        }
        if progress.is_cancelled() {
            return Err(DriveError::Cancelled);
        }
        Ok(Step::Continue)
    }

    async fn query(&self, a: &Attempt<'_>) -> Result<SliceState, DriveError> {
        let value = self.slice(a, false, None).await?;
        serde_json::from_value(value).map_err(|e| unexpected(FILES_UPLOAD, e))
    }

    async fn send_data(
        &self,
        a: &Attempt<'_>,
        offset: u64,
        length: u64,
        chunk_end: bool,
        progress: &dyn Progress,
    ) -> Result<Value, DriveError> {
        let sent = Arc::new(AtomicU64::new(0));
        let notify = Arc::new(tokio::sync::Notify::new());
        let body = file_body(&a.req.local_path, offset, length, sent.clone(), notify.clone()).await?;
        let request = self.slice(a, chunk_end, Some((body, length)));
        let report = async {
            loop {
                notify.notified().await;
                progress.update(offset + sent.load(Ordering::Relaxed), a.key.size);
            }
        };
        tokio::select! {
            result = request => result,
            () = report => unreachable!("the progress loop never ends"),
        }
    }

    /// `data: None` is the size query, which is safe to resend after a re-login. A data request is
    /// never resent: the NAS appends blindly (large-upload.md §3.3), so the caller queries again.
    async fn slice(
        &self,
        a: &Attempt<'_>,
        chunk_end: bool,
        data: Option<(reqwest::Body, u64)>,
    ) -> Result<Value, DriveError> {
        let path = self.session.paths().path(FILES_UPLOAD);
        let on_expiry = match (&data, a.reauthenticated) {
            (_, true) => OnExpiry::Fail,
            (Some(_), false) => OnExpiry::ReloginOnly,
            (None, false) => OnExpiry::Resend,
        };
        let data = std::sync::Mutex::new(data);
        let request =
            SliceRequest { target_path: &a.target, tmp_id: &a.tmp_id, modified_time: a.req.modified_time, chunk_end };
        let request = &request;
        self.session
            .send(FILES_UPLOAD, Channel::Transfer, on_expiry, |channels, tokens| {
                let (body, length) = data.lock().expect("body lock").take().unwrap_or_else(|| (Bytes::new().into(), 0));
                async move {
                    let target =
                        Target { client: &channels.transfer, base_url: &channels.base_url, path, tokens: &tokens };
                    raw::slice_upload(target, FILES_UPLOAD.version, request, body, length).await
                }
            })
            .await
    }

    /// 1054: wait with `lock_backoff`, or start over when re-sending is faster than waiting.
    async fn on_locked(
        &self,
        a: &mut Attempt<'_>,
        journal: &dyn UploadJournal,
        progress: &dyn Progress,
    ) -> Result<Step, DriveError> {
        if progress.is_cancelled() {
            return Err(DriveError::Cancelled);
        }
        let now = self.clock.now();
        let lock = a.lock.get_or_insert(LockWait { since: now, queries: 0 });
        let waited = now.duration_since(lock.since);
        let remaining = self.cfg.lock_max_wait.saturating_sub(waited);
        if self.cfg.restart_on_lock && self.resend_is_faster(&a.key, &a.tmp_id, remaining) {
            tracing::debug!("temporary file locked; re-sending is faster than waiting");
            self.restart(a, journal)?;
            return Ok(Step::Continue);
        }
        if remaining.is_zero() {
            return Err(DriveError::UploadLocked);
        }
        let backoff = &self.cfg.lock_backoff;
        let delay = backoff.get(lock.queries).or(backoff.last()).copied().unwrap_or(remaining).min(remaining);
        lock.queries += 1;
        self.clock.sleep(delay).await;
        Ok(Step::Continue)
    }

    fn resend_is_faster(&self, key: &UploadKey, tmp_id: &str, remaining: Duration) -> bool {
        let stats = self.uploads.lock().expect("upload stats lock");
        let Some(stats) = stats.get(key) else { return false };
        let (Some(speed), Some((confirmed_tmp, confirmed))) = (stats.speed, &stats.confirmed) else { return false };
        confirmed_tmp == tmp_id && (*confirmed as f64 / speed) < remaining.as_secs_f64()
    }

    /// The last response may have been lost after the NAS finished the file (large-upload.md §1 step 5).
    async fn check_lost_final(&self, a: &mut Attempt<'_>, journal: &dyn UploadJournal) -> Result<Step, DriveError> {
        match files::get(&self.session, &a.target).await {
            Ok(item) if item.size == a.key.size && item.modified_time == a.req.modified_time => {
                Ok(Step::Finished(item))
            }
            Ok(_) | Err(DriveError::NotFound) => {
                self.restart(a, journal)?;
                Ok(Step::Continue)
            }
            Err(e) => Err(e),
        }
    }

    fn restart(&self, a: &mut Attempt<'_>, journal: &dyn UploadJournal) -> Result<(), DriveError> {
        let tmp_id = new_tmp_id();
        journal.save(&a.key, &tmp_id).map_err(journal_error)?;
        a.tmp_id = tmp_id;
        a.tmp_from_journal = false;
        a.sent_data = false;
        a.lock = None;
        Ok(())
    }

    fn remember_confirmed(&self, key: &UploadKey, tmp_id: &str, size: u64) {
        let mut stats = self.uploads.lock().expect("upload stats lock");
        stats.entry(key.clone()).or_default().confirmed = Some((tmp_id.to_owned(), size));
    }

    fn remember_speed(&self, key: &UploadKey, bytes: u64, elapsed: Duration) {
        if bytes == 0 || elapsed.is_zero() {
            return;
        }
        let mut stats = self.uploads.lock().expect("upload stats lock");
        stats.entry(key.clone()).or_default().speed = Some(bytes as f64 / elapsed.as_secs_f64());
    }
}

async fn file_body(
    path: &std::path::Path,
    offset: u64,
    length: u64,
    sent: Arc<AtomicU64>,
    notify: Arc<tokio::sync::Notify>,
) -> Result<reqwest::Body, DriveError> {
    let mut file = tokio::fs::File::open(path).await.map_err(local_io)?;
    file.seek(std::io::SeekFrom::Start(offset)).await.map_err(local_io)?;
    let stream = ReaderStream::with_capacity(file.take(length), READ_BUFFER).inspect(move |chunk| {
        if let Ok(chunk) = chunk {
            sent.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            notify.notify_one();
        }
    });
    Ok(reqwest::Body::wrap_stream(stream))
}
