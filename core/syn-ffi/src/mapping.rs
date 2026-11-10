//! `Item` → `FpItem`, the domain root item, and the page token.

use drive_model::{Item, ItemKind};
use sync_core::{ItemVersion, ROOT_CONTAINER};

use crate::{CoreError, FpCapabilities, FpItem, FpPage};

const ROOT_NAME: &str = "Synonym";

/// The domain root. It has no store row; its name must not be empty (File Provider aborts the
/// extension for a root item without a filename).
#[uniffi::export]
pub fn root_item() -> FpItem {
    FpItem {
        id: ROOT_CONTAINER.into(),
        parent_id: ROOT_CONTAINER.into(),
        name: ROOT_NAME.into(),
        is_folder: true,
        size: 0,
        modified_time: 0,
        content_version: b"root".to_vec(),
        metadata_version: vec![0; 8],
        capabilities: FpCapabilities {
            read: true,
            write: false,
            rename: false,
            reparent: false,
            delete: false,
            add_sub_items: false,
        },
    }
}

pub(crate) fn is_view_root(item: &Item) -> bool {
    item.parent_id.as_str() == ROOT_CONTAINER
}

/// An item without a stored version: the version comes from `sync-core`'s one definition.
pub(crate) fn fp_item(item: &Item) -> FpItem {
    fp_item_versioned(item, ItemVersion::of(item))
}

pub(crate) fn fp_item_versioned(item: &Item, version: ItemVersion) -> FpItem {
    let is_folder = item.kind == ItemKind::Folder;
    let c = item.capabilities;
    let movable = !is_view_root(item);
    FpItem {
        id: item.file_id.to_string(),
        parent_id: item.parent_id.to_string(),
        name: item.name.clone(),
        is_folder,
        size: item.size,
        modified_time: item.modified_time,
        content_version: version.content.into_bytes(),
        metadata_version: version.metadata.to_be_bytes().to_vec(),
        capabilities: FpCapabilities {
            read: c.can_read,
            write: c.can_write,
            rename: c.can_rename && movable,
            reparent: c.can_organize && movable,
            delete: c.can_delete && movable,
            add_sub_items: is_folder && c.can_write,
        },
    }
}

/// A page token is the offset as 8 bytes big-endian; `None` is offset 0.
pub(crate) fn page_offset(page: Option<&[u8]>) -> Result<usize, CoreError> {
    match page {
        None => Ok(0),
        Some(bytes) => {
            let bytes: [u8; 8] =
                bytes.try_into().map_err(|_| CoreError::Internal { detail: "page token is not 8 bytes".into() })?;
            Ok(usize::try_from(u64::from_be_bytes(bytes)).unwrap_or(usize::MAX))
        }
    }
}

pub(crate) fn page(items: &[Item], offset: usize, page_size: usize) -> FpPage {
    let start = offset.min(items.len());
    let end = start.saturating_add(page_size).min(items.len());
    let next_page = (end < items.len()).then(|| (end as u64).to_be_bytes().to_vec());
    FpPage { items: items[start..end].iter().map(fp_item).collect(), next_page }
}
