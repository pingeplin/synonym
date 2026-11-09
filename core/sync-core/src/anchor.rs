use crate::SyncError;

/// File Provider sync anchor: the store's identity plus the newest journal sequence number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Anchor {
    pub store_id: u64,
    pub seq: u64,
}

impl Anchor {
    /// `store_id` then `seq`, both big-endian.
    pub fn to_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&self.store_id.to_be_bytes());
        out[8..].copy_from_slice(&self.seq.to_be_bytes());
        out
    }

    pub fn from_bytes(b: &[u8]) -> Result<Anchor, SyncError> {
        let bytes: &[u8; 16] = b.try_into().map_err(|_| SyncError::InvalidAnchor)?;
        let (store_id, seq) = bytes.split_at(8);
        Ok(Anchor {
            store_id: u64::from_be_bytes(store_id.try_into().expect("8 bytes")),
            seq: u64::from_be_bytes(seq.try_into().expect("8 bytes")),
        })
    }
}
