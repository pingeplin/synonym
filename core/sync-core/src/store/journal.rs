use super::db;
use super::{Changes, SyncStore};
use crate::{Anchor, SyncError};

impl SyncStore {
    pub fn current_anchor(&self) -> Result<Anchor, SyncError> {
        self.read(|tx| Ok(Anchor { store_id: self.store_id, seq: db::max_seq(tx)? }))
    }

    pub fn changes_since(&self, anchor: Anchor) -> Result<Changes, SyncError> {
        if anchor.store_id != self.store_id {
            return Err(SyncError::AnchorExpired);
        }
        self.read(|tx| {
            let current = Anchor { store_id: self.store_id, seq: db::max_seq(tx)? };
            if anchor.seq == current.seq {
                return Ok(Changes { updated: Vec::new(), deleted: Vec::new(), next: anchor });
            }
            if anchor.seq > current.seq {
                return Err(SyncError::InvalidAnchor);
            }
            let oldest = db::min_seq(tx)?.unwrap_or(0);
            if anchor.seq + 1 < oldest {
                return Err(SyncError::AnchorExpired);
            }
            let mut changes = Changes { updated: Vec::new(), deleted: Vec::new(), next: current };
            for id in db::journal_ids_after(tx, anchor.seq)? {
                match db::row(tx, &id)? {
                    Some(row) => changes.updated.push(row.item),
                    None => changes.deleted.push(id),
                }
            }
            Ok(changes)
        })
    }
}
