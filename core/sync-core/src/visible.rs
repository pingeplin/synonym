//! The visible fields of an item: what Finder shows and what decides whether a change is sent.
//! `change_id` is not a visible field.

use drive_model::{Capabilities, Item, ItemKind};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemVersion {
    /// `Item.hash`.
    pub content: String,
    /// Digest of the visible fields. Stable across processes and runs.
    pub metadata: u64,
}

impl ItemVersion {
    pub(crate) fn of(item: &Item) -> Self {
        ItemVersion { content: item.hash.clone(), metadata: metadata_digest(item) }
    }
}

/// The one definition of the visible fields, in digest order: `name`, `parent_id`, `kind`, `size`,
/// `hash`, `modified_time`, `capabilities`.
fn visible_fields(item: &Item) -> [Vec<u8>; 7] {
    [
        item.name.as_bytes().to_vec(),
        item.parent_id.as_str().as_bytes().to_vec(),
        kind_tag(item.kind).as_bytes().to_vec(),
        item.size.to_be_bytes().to_vec(),
        item.hash.as_bytes().to_vec(),
        item.modified_time.to_be_bytes().to_vec(),
        item.capabilities.to_bytes().to_vec(),
    ]
}

pub(crate) fn same_visible(a: &Item, b: &Item) -> bool {
    visible_fields(a) == visible_fields(b)
}

/// SHA-256 over the length-prefixed visible fields; the first 8 bytes, big-endian.
/// Changing this encoding makes Finder treat every item as modified.
fn metadata_digest(item: &Item) -> u64 {
    let mut h = Sha256::new();
    for field in visible_fields(item) {
        h.update((field.len() as u64).to_be_bytes());
        h.update(&field);
    }
    let digest = h.finalize();
    u64::from_be_bytes(digest[..8].try_into().expect("8 bytes"))
}

pub(crate) fn kind_tag(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::File => "file",
        ItemKind::Folder => "folder",
    }
}

pub(crate) fn kind_from_tag(tag: &str) -> Option<ItemKind> {
    match tag {
        "file" => Some(ItemKind::File),
        "folder" => Some(ItemKind::Folder),
        _ => None,
    }
}

/// Inverse of `Capabilities::to_bytes` (one bit per flag, declaration order, most significant bit first).
pub fn capabilities_from_bytes(bytes: [u8; 2]) -> Capabilities {
    let bits = u16::from_be_bytes(bytes);
    let flag = |i: u32| bits & (1 << (15 - i)) != 0;
    Capabilities {
        can_auto_lock: flag(0),
        can_comment: flag(1),
        can_delete: flag(2),
        can_download: flag(3),
        can_encrypt: flag(4),
        can_lock: flag(5),
        can_organize: flag(6),
        can_preview: flag(7),
        can_read: flag(8),
        can_rename: flag(9),
        can_share: flag(10),
        can_sync: flag(11),
        can_write: flag(12),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_flags() -> Vec<Capabilities> {
        (0..13)
            .map(|i| {
                let mut c = Capabilities::default();
                let flags = [
                    &mut c.can_auto_lock,
                    &mut c.can_comment,
                    &mut c.can_delete,
                    &mut c.can_download,
                    &mut c.can_encrypt,
                    &mut c.can_lock,
                    &mut c.can_organize,
                    &mut c.can_preview,
                    &mut c.can_read,
                    &mut c.can_rename,
                    &mut c.can_share,
                    &mut c.can_sync,
                    &mut c.can_write,
                ];
                *flags.into_iter().nth(i).unwrap() = true;
                c
            })
            .collect()
    }

    #[test]
    fn capabilities_round_trip_through_drive_model_encoding() {
        let all = Capabilities {
            can_auto_lock: true,
            can_comment: true,
            can_delete: true,
            can_download: true,
            can_encrypt: true,
            can_lock: true,
            can_organize: true,
            can_preview: true,
            can_read: true,
            can_rename: true,
            can_share: true,
            can_sync: true,
            can_write: true,
        };
        let mut cases = single_flags();
        cases.push(Capabilities::default());
        cases.push(all);
        for c in cases {
            assert_eq!(capabilities_from_bytes(c.to_bytes()), c);
        }
    }
}
