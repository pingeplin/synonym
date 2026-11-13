use std::collections::HashSet;

use drive_model::{Capabilities, DriveRead, DriveWrite, FileId, ItemKind, View, ViewKind};
use serde_json::Value;
use syno_drive::{DriveConfig, MY_DRIVE_NAME};

use crate::mock_nas::FILES;
use crate::support::env;

#[tokio::test]
async fn s3_list_views_returns_my_drive_and_each_team_folder() {
    let env = env().await;
    let team_a = env.nas.state().tree.add_team_folder("Team A");
    let team_b = env.nas.state().tree.add_team_folder("Team B");
    let client = env.client().await;

    let views = client.list_views().await.unwrap();

    assert_eq!(
        views,
        [
            View { name: MY_DRIVE_NAME.into(), root: env.nas.my_drive().into(), kind: ViewKind::MyDrive },
            View { name: "Team A".into(), root: team_a.into(), kind: ViewKind::TeamFolder },
            View { name: "Team B".into(), root: team_b.into(), kind: ViewKind::TeamFolder },
        ]
    );
}

#[tokio::test]
async fn s4_list_pages_through_every_child() {
    let env = env().await;
    let folder = env.nas.add_folder(&env.nas.my_drive(), "big");
    let expected: HashSet<String> =
        (0..2_500).map(|i| env.nas.add_file(&folder, &format!("f{i:05}"), vec![], 0)).collect();
    let client = env.client_with(DriveConfig { list_page_size: 1_000, ..DriveConfig::default() }).await;

    let items = client.list(&FileId::from(folder)).await.unwrap();

    let ids: HashSet<String> = items.iter().map(|i| i.file_id.to_string()).collect();
    assert_eq!(items.len(), 2_500);
    assert_eq!(ids, expected);
    let offsets: Vec<String> =
        env.nas.requests_to(FILES, "list").iter().map(|r| r.param("offset").to_owned()).collect();
    assert_eq!(offsets, ["0", "1000", "2000"]);
}

#[tokio::test]
async fn s5_get_maps_the_fixture_fields() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "report.pdf", vec![7; 1234], 1_600_000_000);
    let folder = env.nas.add_folder(&root, "docs");
    let client = env.client().await;

    let item = client.get(&FileId::from(file.clone())).await.unwrap();
    let dir = client.get(&FileId::from(folder)).await.unwrap();

    let wire: Value = env.nas.state().tree.item_json(&file);
    assert_eq!(item.file_id.as_str(), wire["file_id"].as_str().unwrap());
    assert_eq!(item.parent_id.as_str(), wire["parent_id"].as_str().unwrap());
    assert_eq!(item.name, wire["name"].as_str().unwrap());
    assert_eq!(item.size, wire["size"].as_u64().unwrap());
    assert_eq!(item.hash, wire["hash"].as_str().unwrap());
    assert_eq!(item.change_id, wire["change_id"].as_u64().unwrap());
    assert_eq!(item.modified_time, wire["modified_time"].as_i64().unwrap());
    assert_eq!(item.kind, ItemKind::File);
    assert_eq!(dir.kind, ItemKind::Folder);
    assert_eq!(item.capabilities, expected_capabilities(&wire["capabilities"]));
}

fn expected_capabilities(wire: &Value) -> Capabilities {
    let flag = |name: &str| wire[name].as_bool().unwrap_or(false);
    Capabilities {
        can_auto_lock: flag("can_auto_lock"),
        can_comment: flag("can_comment"),
        can_delete: flag("can_delete"),
        can_download: flag("can_download"),
        can_encrypt: flag("can_encrypt"),
        can_lock: flag("can_lock"),
        can_organize: flag("can_organize"),
        can_preview: flag("can_preview"),
        can_read: flag("can_read"),
        can_rename: flag("can_rename"),
        can_share: flag("can_share"),
        can_sync: flag("can_sync"),
        can_write: flag("can_write"),
    }
}

#[tokio::test]
async fn s5_each_capability_flag_maps_to_its_own_field() {
    let env = env().await;
    let root = env.nas.my_drive();
    let fixture = env.nas.state().tree.item_json(&root)["capabilities"].clone();
    let names: Vec<String> = fixture.as_object().unwrap().keys().cloned().collect();
    assert_eq!(names.len(), 13, "the fixture lists 13 flags");
    let client = env.client().await;

    for name in names {
        let file = env.nas.add_file(&root, &name, vec![], 0);
        let one_hot: serde_json::Map<String, Value> =
            fixture.as_object().unwrap().keys().map(|k| (k.clone(), Value::Bool(*k == name))).collect();
        env.nas.state().tree.nodes.get_mut(&file).unwrap().capabilities = Some(Value::Object(one_hot.clone()));

        let item = client.get(&FileId::from(file)).await.unwrap();

        assert_eq!(item.capabilities, expected_capabilities(&Value::Object(one_hot)), "flag {name}");
    }
}

#[tokio::test]
async fn get_of_an_item_in_the_recycle_bin_is_not_found() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "gone.txt", vec![1], 1);
    env.nas.state().tree.remove(&file);
    let client = env.client().await;

    let result = client.get(&FileId::from(file.clone())).await;

    assert_eq!(env.nas.state().tree.item_json(&file)["removed"], Value::Bool(true));
    assert_eq!(result, Err(drive_model::DriveError::NotFound));
}

#[tokio::test]
async fn s9_create_folder_then_rename() {
    let env = env().await;
    let parent = FileId::from(env.nas.my_drive());
    let client = env.client().await;

    let created = client.create_folder(&parent, "new", None).await.unwrap();
    let renamed = client.rename(&created.file_id, "renamed", None).await.unwrap();

    let create = &env.nas.requests_to(FILES, "create")[0];
    assert_eq!(create.param("type"), "\"folder\"");
    assert_eq!(create.param("path"), format!("\"id:{parent}/new\""));
    let update = &env.nas.requests_to(FILES, "update")[0];
    assert_eq!(update.param("name"), "\"renamed\"");
    assert_eq!(update.param("path"), format!("\"id:{}\"", created.file_id));
    assert_eq!(created.kind, ItemKind::Folder);
    assert_eq!(renamed.name, "renamed");
    assert_eq!(renamed.file_id, created.file_id);
    assert_eq!(env.nas.child(parent.as_str(), "renamed"), Some(created.file_id.to_string()));
}
