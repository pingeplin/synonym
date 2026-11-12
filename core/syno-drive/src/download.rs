use std::path::Path;

use drive_model::{DriveError, FileId, Progress};
use futures_util::StreamExt;
use reqwest::StatusCode;
use tokio::fs::File;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::api_info::FILES_DOWNLOAD;
use crate::auth::{Channel, OnExpiry, target};
use crate::client::DriveClient;
use crate::error::local_io;
use crate::files::id_path;
use crate::raw;

enum Attempt {
    Done,
    Interrupted(DriveError),
}

enum Answer {
    Fresh,
    Restart,
    Continue,
    Bad(StatusCode),
}

fn classify(from: Option<u64>, status: StatusCode, range_start: Option<u64>) -> Answer {
    match (from, status) {
        (None, StatusCode::OK) => Answer::Fresh,
        (Some(_), StatusCode::OK) => Answer::Restart,
        (Some(from), StatusCode::PARTIAL_CONTENT) if range_start == Some(from) => Answer::Continue,
        (_, status) => Answer::Bad(status),
    }
}

impl DriveClient {
    /// Streams into `dest` from byte 0; resumes with `Range` after a broken connection.
    pub(crate) async fn download_impl(
        &self,
        id: &FileId,
        dest: &Path,
        progress: &dyn Progress,
    ) -> Result<(), DriveError> {
        let mut file = File::create(dest).await.map_err(local_io)?;
        let mut written = 0u64;
        let mut resumes = 0u32;
        loop {
            match self.download_attempt(id, &mut file, &mut written, progress).await? {
                Attempt::Done => {
                    file.flush().await.map_err(local_io)?;
                    progress.update(written, written);
                    return Ok(());
                }
                Attempt::Interrupted(error) if resumes >= self.cfg.download_resume_attempts => return Err(error),
                Attempt::Interrupted(error) => {
                    tracing::debug!(%error, written, "download interrupted; resuming");
                    resumes += 1;
                }
            }
        }
    }

    async fn download_attempt(
        &self,
        id: &FileId,
        file: &mut File,
        written: &mut u64,
        progress: &dyn Progress,
    ) -> Result<Attempt, DriveError> {
        if progress.is_cancelled() {
            return Err(DriveError::Cancelled);
        }
        let from = (*written > 0).then_some(*written);
        let path = self.session.paths().path(FILES_DOWNLOAD);
        let item = id_path(id);
        let item = item.as_str();
        let sent = self
            .session
            .send(FILES_DOWNLOAD, Channel::Transfer, OnExpiry::Resend, |channels, tokens| async move {
                let target = target(&channels, Channel::Transfer, path, &tokens);
                raw::download(target, item, FILES_DOWNLOAD.version, from).await
            })
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(error @ DriveError::Network(_)) => return Ok(Attempt::Interrupted(error)),
            Err(error) => return Err(error),
        };
        match classify(from, response.status(), range_start(&response)) {
            Answer::Fresh | Answer::Continue => {}
            Answer::Restart => {
                file.set_len(0).await.map_err(local_io)?;
                file.seek(std::io::SeekFrom::Start(0)).await.map_err(local_io)?;
                *written = 0;
            }
            Answer::Bad(status) => {
                return Ok(Attempt::Interrupted(DriveError::Network(format!(
                    "unexpected download answer: HTTP {status}"
                ))));
            }
        }
        let total = *written + response.content_length().unwrap_or(0);
        let mut body = response.bytes_stream();
        while let Some(chunk) = body.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(e) => return Ok(Attempt::Interrupted(DriveError::Network(e.without_url().to_string()))),
            };
            file.write_all(&chunk).await.map_err(local_io)?;
            *written += chunk.len() as u64;
            progress.update(*written, total);
            if progress.is_cancelled() {
                return Err(DriveError::Cancelled);
            }
        }
        Ok(Attempt::Done)
    }
}

/// First byte of `Content-Range: bytes <start>-<end>/<total>`.
fn range_start(response: &reqwest::Response) -> Option<u64> {
    let value = response.headers().get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?;
    value.strip_prefix("bytes ")?.split('-').next()?.parse().ok()
}
