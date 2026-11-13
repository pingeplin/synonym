use drive_model::{Capabilities, DriveError, ExpiryDoubt, FileId, Item, ItemKind, View, ViewKind};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::Value;

use crate::api_info::{Endpoint, FILES_CREATE, FILES_GET, FILES_LIST, FILES_UPDATE, TEAM_FOLDERS_LIST};
use crate::auth::{OnExpiry, Session};
use crate::error::unexpected;
use crate::raw::json_string;

/// `View.name` of My Drive: `Files get /mydrive` answers `name: ""` (live-probe §7.1).
pub const MY_DRIVE_NAME: &str = "My Drive";

pub(crate) fn id_path(id: &FileId) -> String {
    format!("id:{id}")
}

pub(crate) fn child_path(parent: &FileId, name: &str) -> String {
    format!("id:{parent}/{name}")
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireCapabilities {
    can_auto_lock: bool,
    can_comment: bool,
    can_delete: bool,
    can_download: bool,
    can_encrypt: bool,
    can_lock: bool,
    can_organize: bool,
    can_preview: bool,
    can_read: bool,
    can_rename: bool,
    can_share: bool,
    can_sync: bool,
    can_write: bool,
}

impl From<WireCapabilities> for Capabilities {
    fn from(w: WireCapabilities) -> Self {
        Capabilities {
            can_auto_lock: w.can_auto_lock,
            can_comment: w.can_comment,
            can_delete: w.can_delete,
            can_download: w.can_download,
            can_encrypt: w.can_encrypt,
            can_lock: w.can_lock,
            can_organize: w.can_organize,
            can_preview: w.can_preview,
            can_read: w.can_read,
            can_rename: w.can_rename,
            can_share: w.can_share,
            can_sync: w.can_sync,
            can_write: w.can_write,
        }
    }
}

/// The fields of a `Files get` v3 / `list` v2 item that `Item` keeps (fixtures: files_get_file.json).
#[derive(Deserialize)]
struct WireItem {
    file_id: String,
    parent_id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    size: u64,
    hash: String,
    change_id: u64,
    modified_time: i64,
    #[serde(default)]
    capabilities: WireCapabilities,
    #[serde(default)]
    removed: bool,
}

impl From<WireItem> for Item {
    fn from(w: WireItem) -> Self {
        Item {
            file_id: FileId::from(w.file_id),
            parent_id: FileId::from(w.parent_id),
            name: w.name,
            kind: if w.kind == "dir" { ItemKind::Folder } else { ItemKind::File },
            size: w.size,
            hash: w.hash,
            change_id: w.change_id,
            modified_time: w.modified_time,
            capabilities: w.capabilities.into(),
        }
    }
}

fn decode<T: for<'de> Deserialize<'de>>(endpoint: Endpoint, value: Value) -> Result<T, DriveError> {
    serde_json::from_value(value).map_err(|e| unexpected(endpoint, e))
}

pub(crate) fn decode_item(endpoint: Endpoint, value: Value) -> Result<Item, DriveError> {
    decode::<WireItem>(endpoint, value).map(Item::from)
}

/// `get` on an item in the recycle bin succeeds with `removed: true` (live-probe §7.3c).
/// It is treated as `NotFound`, like `list` and path lookups do (spec 2611.0004).
fn decode_live_item(endpoint: Endpoint, value: Value) -> Result<Item, DriveError> {
    let wire: WireItem = decode(endpoint, value)?;
    if wire.removed {
        return Err(DriveError::NotFound);
    }
    Ok(wire.into())
}

#[derive(Deserialize)]
struct Page<T> {
    items: Vec<T>,
    total: u64,
}

#[derive(Deserialize)]
struct WireTeamFolder {
    file_id: String,
    name: String,
}

async fn all_pages<T: for<'de> Deserialize<'de>>(
    session: &Session,
    endpoint: Endpoint,
    page_size: u32,
    base: &[(&str, String)],
) -> Result<Vec<T>, DriveError> {
    let mut out = Vec::new();
    loop {
        let mut params = base.to_vec();
        params.push(("offset", out.len().to_string()));
        params.push(("limit", page_size.to_string()));
        let page: Page<T> = decode(endpoint, session.control(endpoint, &params).await?)?;
        let empty = page.items.is_empty();
        out.extend(page.items);
        if empty || out.len() as u64 >= page.total {
            return Ok(out);
        }
    }
}

pub(crate) async fn get(session: &Session, path: &str) -> Result<Item, DriveError> {
    let value = session.control(FILES_GET, &[("path", json_string(path))]).await?;
    decode_live_item(FILES_GET, value)
}

/// Reads the doubt's witness with the tokens the session has now, never logging in again, and
/// lets the doubt judge it. A read that fails explains nothing. Boxed: `Session::send` awaits it
/// and it is itself a `send`.
pub(crate) fn explained<'a>(session: &'a Session, doubt: &'a dyn ExpiryDoubt) -> BoxFuture<'a, bool> {
    Box::pin(async move {
        let params = [("path", json_string(&id_path(doubt.witness())))];
        let read = session.control_on(FILES_GET, &params, OnExpiry::Fail).await;
        read.and_then(|value| decode_live_item(FILES_GET, value)).is_ok_and(|witness| doubt.explains(&witness))
    })
}

pub(crate) async fn list(session: &Session, page_size: u32, folder: &FileId) -> Result<Vec<Item>, DriveError> {
    let base = [
        ("path", json_string(&id_path(folder))),
        ("sort_by", json_string("name")),
        ("sort_direction", json_string("asc")),
    ];
    let items: Vec<WireItem> = all_pages(session, FILES_LIST, page_size, &base).await?;
    Ok(items.into_iter().map(Item::from).collect())
}

pub(crate) async fn list_views(session: &Session, page_size: u32) -> Result<Vec<View>, DriveError> {
    let my_drive = get(session, "/mydrive").await?;
    let teams: Vec<WireTeamFolder> = all_pages(session, TEAM_FOLDERS_LIST, page_size, &[]).await?;
    let mut views = vec![View { name: MY_DRIVE_NAME.to_owned(), root: my_drive.file_id, kind: ViewKind::MyDrive }];
    views.extend(teams.into_iter().map(|t| View {
        name: t.name,
        root: FileId::from(t.file_id),
        kind: ViewKind::TeamFolder,
    }));
    Ok(views)
}

pub(crate) async fn create_folder(
    session: &Session,
    parent: &FileId,
    name: &str,
    doubt: Option<&dyn ExpiryDoubt>,
) -> Result<Item, DriveError> {
    let params = [("path", json_string(&child_path(parent, name))), ("type", json_string("folder"))];
    decode_item(FILES_CREATE, session.control_on(FILES_CREATE, &params, OnExpiry::asking(doubt)).await?)
}

pub(crate) async fn rename(
    session: &Session,
    id: &FileId,
    name: &str,
    doubt: Option<&dyn ExpiryDoubt>,
) -> Result<Item, DriveError> {
    let params = [("path", json_string(&id_path(id))), ("name", json_string(name))];
    decode_item(FILES_UPDATE, session.control_on(FILES_UPDATE, &params, OnExpiry::asking(doubt)).await?)
}
