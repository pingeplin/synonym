//! Cancellation and progress from Swift. UniFFI 0.32.2 does not pass a Swift `Task` cancellation to
//! the Rust future, so the File Provider `Progress.cancellationHandler` calls `CancelToken::cancel`.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

use crate::CoreError;

#[uniffi::export(with_foreign)]
pub trait ProgressSink: Send + Sync {
    fn update(&self, done: u64, total: u64);
}

#[derive(uniffi::Object, Debug, Default)]
pub struct CancelToken {
    cancelled: AtomicBool,
    notify: Notify,
}

#[uniffi::export]
impl CancelToken {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl CancelToken {
    async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    /// Runs `op` until it finishes or the token is cancelled; on cancel the future is dropped.
    pub(crate) async fn run<T>(&self, op: impl Future<Output = Result<T, CoreError>>) -> Result<T, CoreError> {
        tokio::select! {
            biased;
            () = self.cancelled() => Err(CoreError::Cancelled),
            result = op => result,
        }
    }
}

/// The `syno-drive` view of a Swift progress sink plus its cancel token.
pub(crate) struct Transfer<'a> {
    pub sink: &'a dyn ProgressSink,
    pub cancel: &'a CancelToken,
}

impl drive_model::Progress for Transfer<'_> {
    fn update(&self, done: u64, total: u64) {
        self.sink.update(done, total);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}
