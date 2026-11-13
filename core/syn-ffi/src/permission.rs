//! Whether an unclassified `Files` 1002 on a write is a missing permission
//! (spec 2611.0006 "沒有寫入權限的判斷"). The NAS has no code of its own for it.

use drive_model::{Capabilities, FileId};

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

pub(crate) fn may_be_permission(error: &CoreError) -> bool {
    matches!(error, CoreError::Api { code: FILES_UNCLASSIFIED, api } if api == FILES_API)
}
