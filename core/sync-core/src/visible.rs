//! The visible fields of an item: what Finder shows and what decides whether a change is sent.
//! `change_id` is not a visible field.

use drive_model::{Item, ItemKind};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemVersion {
    /// `Item.hash`.
    pub content: String,
    /// Digest of the visible fields. Stable across processes and runs.
    pub metadata: u64,
}

impl ItemVersion {
    pub fn of(item: &Item) -> Self {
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
