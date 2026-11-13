//! Whether an unclassified `Files` 1002 on a write is a missing permission
//! (spec 2611.0006 "沒有寫入權限的判斷"). The NAS has no code of its own for it.

use std::sync::Mutex;

use drive_model::{Capabilities, ExpiryDoubt, FileId, Item};

use crate::CoreError;
use crate::error::FILES_API;

/// Measured for a write without permission, and also for a logged-out session and for a rename
/// to `\`, `.` or `..` (docs/research/nas-error-codes.md §3.2).
const FILES_UNCLASSIFIED: i64 = 1002;

/// The capability a refused write needed, and the item whose `Capabilities` hold it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Needs<'a> {
    /// `create`, `upload` of a new name, and `move` into: the receiving folder's `can_write`.
    WriteInto(&'a FileId),
    /// `update`: the renamed item's own `can_rename`.
    Rename(&'a FileId),
}

impl<'a> Needs<'a> {
    pub(crate) fn item(self) -> &'a FileId {
        match self {
            Needs::WriteInto(folder) => folder,
            Needs::Rename(item) => item,
        }
    }

    pub(crate) fn granted_by(self, capabilities: &Capabilities) -> bool {
        match self {
            Needs::WriteInto(_) => capabilities.can_write,
            Needs::Rename(_) => capabilities.can_rename,
        }
    }
}

/// The permission question of one write, as `syno-drive` asks it before its re-login
/// (spec 2611.0006 "先問，再重新登入"). It keeps what the NAS answered.
pub(crate) struct Question<'a> {
    needs: Needs<'a>,
    granted: Mutex<Option<bool>>,
}

impl<'a> Question<'a> {
    pub(crate) fn new(needs: Needs<'a>) -> Self {
        Question { needs, granted: Mutex::new(None) }
    }

    pub(crate) fn needs(&self) -> Needs<'a> {
        self.needs
    }

    /// Drops the answer of an earlier run of the write: it came from a session that is gone.
    pub(crate) fn forget(&self) {
        *self.answer() = None;
    }

    /// Whether the NAS granted the capability; `None` when the question got no answer.
    pub(crate) fn granted(&self) -> Option<bool> {
        *self.answer()
    }

    fn answer(&self) -> std::sync::MutexGuard<'_, Option<bool>> {
        self.granted.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl ExpiryDoubt for Question<'_> {
    fn witness(&self) -> &FileId {
        self.needs.item()
    }

    fn explains(&self, witness: &Item) -> bool {
        let granted = self.needs.granted_by(&witness.capabilities);
        *self.answer() = Some(granted);
        !granted
    }
}

pub(crate) fn may_be_permission(error: &CoreError) -> bool {
    matches!(error, CoreError::Api { code: FILES_UNCLASSIFIED, api } if api == FILES_API)
}
