use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use drive_model::UploadKey;

/// What this `DriveClient` measured for one upload.
#[derive(Debug, Clone, Default)]
struct UploadStats {
    /// Bytes per second of the last completed data request.
    speed: Option<f64>,
    /// `uploaded_size` of the last answer, for `tmp_id`.
    confirmed: Option<(String, u64)>,
}

#[derive(Default)]
pub(crate) struct UploadStatsBook(Mutex<HashMap<UploadKey, UploadStats>>);

impl UploadStatsBook {
    pub(crate) fn confirm(&self, key: &UploadKey, tmp_id: &str, size: u64) {
        let mut stats = self.0.lock().expect("upload stats lock");
        stats.entry(key.clone()).or_default().confirmed = Some((tmp_id.to_owned(), size));
    }

    pub(crate) fn record_speed(&self, key: &UploadKey, bytes: u64, elapsed: Duration) {
        if bytes == 0 || elapsed.is_zero() {
            return;
        }
        let mut stats = self.0.lock().expect("upload stats lock");
        stats.entry(key.clone()).or_default().speed = Some(bytes as f64 / elapsed.as_secs_f64());
    }

    pub(crate) fn resend_is_faster(&self, key: &UploadKey, tmp_id: &str, remaining: Duration) -> bool {
        let stats = self.0.lock().expect("upload stats lock");
        let Some(stats) = stats.get(key) else { return false };
        let (Some(speed), Some((confirmed_tmp, confirmed))) = (stats.speed, &stats.confirmed) else { return false };
        confirmed_tmp == tmp_id && (*confirmed as f64 / speed) < remaining.as_secs_f64()
    }

    pub(crate) fn forget(&self, key: &UploadKey) {
        self.0.lock().expect("upload stats lock").remove(key);
    }
}
