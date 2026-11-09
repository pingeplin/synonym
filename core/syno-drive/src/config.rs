use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveConfig {
    pub list_page_size: u32,
    pub chunk_size: u64,
    /// Waits between upload queries while the NAS answers 1054; the last value repeats.
    pub lock_backoff: Vec<Duration>,
    pub lock_max_wait: Duration,
    /// `false`: always wait on 1054, never restart with a new `tmp_id`.
    pub restart_on_lock: bool,
    pub download_resume_attempts: u32,
    pub task_poll_interval: Duration,
    /// Past this, `move_to` and `delete` return `TaskOutcome::Unknown`.
    pub task_max_wait: Duration,
}

impl Default for DriveConfig {
    fn default() -> Self {
        Self {
            list_page_size: 1_000,
            chunk_size: 32 * 1024 * 1024,
            lock_backoff: [5, 10, 20, 40, 60].map(Duration::from_secs).to_vec(),
            lock_max_wait: Duration::from_secs(12 * 60),
            restart_on_lock: true,
            download_resume_attempts: 3,
            task_poll_interval: Duration::from_secs(1),
            task_max_wait: Duration::from_secs(10 * 60),
        }
    }
}
