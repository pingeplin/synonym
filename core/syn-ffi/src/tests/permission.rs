//! S63–S76: a `Files` 1002 on a write becomes `PermissionDenied` only when the NAS says that the
//! account lacks the capability, and it is asked before the re-login where the rule covers the
//! write (spec 2611.0006 "沒有寫入權限的判斷", "先問，再重新登入").

use std::time::Duration;

use drive_model::{Capabilities, DriveError, FileId};
use sync_core::ROOT_CONTAINER;

use super::fake::{Method, Outcome, Step};
use super::{Env, sink, token};
use crate::{CoreError, FpItem, FpModify};

const FILES: &str = "SYNO.SynologyDrive.Files";

fn files_1002(method: &str) -> DriveError {
    DriveError::Api { code: 1002, api: FILES.into(), method: method.into() }
}

fn api(code: i64) -> CoreError {
    CoreError::Api { code, api: FILES.into() }
}

/// Every flag is true except the ones `clear` turns off.
fn all_but(clear: impl FnOnce(&mut Capabilities)) -> Capabilities {
    let mut capabilities = Capabilities {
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
    clear(&mut capabilities);
    capabilities
}

fn no_write() -> Capabilities {
    all_but(|c| c.can_write = false)
}

fn no_rename() -> Capabilities {
    all_but(|c| c.can_rename = false)
}

/// What `create_item` sends: a folder (`Files create`) or a new file (`Files upload`).
#[derive(Clone, Copy)]
enum New {
    Folder,
    File,
}

impl New {
    fn method(self) -> Method {
        match self {
            New::Folder => Method::CreateFolder,
            New::File => Method::Upload,
        }
    }

    fn refusal(self) -> DriveError {
        match self {
            New::Folder => files_1002("create"),
            New::File => files_1002("upload"),
        }
    }
}

/// A synced and listed store with My Drive and the team folder `T`, both empty.
async fn env_with_team(team: Capabilities) -> (Env, FileId) {
    let env = Env::new();
    let t = env.fake().add_team_folder("T");
    env.fake().set_capabilities(&t, team);
    env.sync().await;
    env.list_into_store(&t);
    env.list_into_store(&env.my_drive());
    (env, t)
}

/// Like `env_with_team`, with the file `a.txt` in `T`.
async fn env_with_team_file(team: Capabilities, file: Capabilities) -> (Env, FileId, FileId) {
    let env = Env::new();
    let t = env.fake().add_team_folder("T");
    let a = env.drive.add_file(&t, "a.txt", b"a");
    env.fake().set_capabilities(&t, team);
    env.fake().set_capabilities(&a, file);
    env.sync().await;
    env.list_into_store(&t);
    env.list_into_store(&env.my_drive());
    (env, t, a)
}

async fn create(env: &Env, parent: &str, new: New) -> Result<FpItem, CoreError> {
    match new {
        New::Folder => env.core.create_item(parent, "dir", true, None, 0, sink().as_ref(), &token()).await,
        New::File => {
            let content = env.local_file("c", b"content");
            env.core.create_item(parent, "new.txt", false, Some(&content), 0, sink().as_ref(), &token()).await
        }
    }
}

async fn modify(env: &Env, id: &FileId, changes: FpModify) -> Result<FpItem, CoreError> {
    env.core.modify_item(id.as_str(), &changes, None, 0, sink().as_ref(), &token()).await
}

fn rename_to(name: &str) -> FpModify {
    FpModify { new_name: Some(name.into()), ..FpModify::default() }
}

fn move_to(parent: &FileId) -> FpModify {
    FpModify { new_parent: Some(parent.to_string()), ..FpModify::default() }
}

fn stored_name(env: &Env, id: &FileId) -> Option<String> {
    env.store().item(id).unwrap().map(|(item, _)| item.name)
}

/// The write was refused, and the witness was read before any re-login.
fn asked_first(write: Method) -> Vec<Step> {
    vec![Step::Request(write), Step::Request(Method::Get)]
}

/// The witness did not end the write: one re-login, then one resend.
fn asked_then_resent(write: Method) -> Vec<Step> {
    vec![Step::Request(write), Step::Request(Method::Get), Step::Relogin, Step::Request(write)]
}

/// Like `asked_then_resent`, with the question asked again after the resend.
fn asked_twice(write: Method) -> Vec<Step> {
    let mut steps = asked_then_resent(write);
    steps.push(Step::Request(Method::Get));
    steps
}

#[tokio::test]
async fn s63_a_refused_create_or_upload_into_a_read_only_folder_is_permission_denied() {
    for new in [New::Folder, New::File] {
        let (env, t) = env_with_team(no_write()).await;
        env.drive.fail_next(new.method(), new.refusal());

        let created = create(&env, t.as_str(), new).await;

        assert_eq!(created, Err(CoreError::PermissionDenied));
        assert_eq!(env.drive.steps(), asked_first(new.method()));
        assert_eq!(env.store().children(&t).unwrap(), Some(Vec::new()));
    }
}

#[tokio::test]
async fn s64_a_refused_rename_of_an_item_that_cannot_be_renamed_is_permission_denied() {
    let (env, _t, a) = env_with_team_file(all_but(|_| ()), no_rename()).await;
    env.drive.fail_next(Method::Rename, files_1002("update"));

    let renamed = modify(&env, &a, rename_to("b.txt")).await;

    assert_eq!(renamed, Err(CoreError::PermissionDenied));
    assert_eq!(env.drive.steps(), asked_first(Method::Rename));
    assert_eq!(stored_name(&env, &a), Some("a.txt".to_owned()));
}

#[tokio::test]
async fn s65_a_refused_move_into_a_read_only_folder_is_permission_denied() {
    let (env, t) = env_with_team(no_write()).await;
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    env.list_into_store(&root);
    env.drive.next_outcome(Method::MoveTo, Outcome::Failed(1002));

    let moved = modify(&env, &a, move_to(&t)).await;

    assert_eq!(moved, Err(CoreError::PermissionDenied));
    assert_eq!(env.drive.steps(), asked_first(Method::MoveTo));
    assert_eq!(env.fake().item(&a).unwrap().parent_id, root);
}

#[tokio::test]
async fn s66_a_refused_create_or_upload_into_a_writable_folder_stays_an_api_error() {
    for new in [New::Folder, New::File] {
        let (env, t) = env_with_team(no_rename()).await;
        env.drive.keep_failing(new.method(), new.refusal());

        let created = create(&env, t.as_str(), new).await;

        assert_eq!(created, Err(api(1002)));
        assert_eq!(env.drive.steps(), asked_then_resent(new.method()));
    }
}

#[tokio::test]
async fn s66_a_refused_rename_of_an_item_that_can_be_renamed_stays_an_api_error() {
    let (env, _t, a) = env_with_team_file(no_write(), no_write()).await;
    env.drive.keep_failing(Method::Rename, files_1002("update"));

    let renamed = modify(&env, &a, rename_to("..")).await;

    assert_eq!(renamed, Err(api(1002)));
    assert_eq!(env.drive.steps(), asked_then_resent(Method::Rename));
}

#[tokio::test]
async fn s66_a_refused_move_into_a_writable_folder_stays_an_api_error() {
    let (env, t) = env_with_team(all_but(|_| ())).await;
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    env.fake().set_capabilities(&root, no_write());
    env.fake().set_capabilities(&a, no_write());
    env.list_into_store(&root);
    env.drive.next_outcome(Method::MoveTo, Outcome::Failed(1002));

    let moved = modify(&env, &a, move_to(&t)).await;

    assert_eq!(moved, Err(api(1002)));
    assert_eq!(env.drive.steps(), asked_first(Method::MoveTo));
}

#[tokio::test]
async fn s67_other_codes_and_other_apis_are_not_asked_about() {
    let none = Capabilities::default();
    let (env, t, a) = env_with_team_file(none, none).await;
    let other_code = DriveError::Api { code: 1000, api: FILES.into(), method: "create".into() };
    let other_api = "SYNO.SynologyDrive.TeamFolders";
    let other_api_1002 = DriveError::Api { code: 1002, api: other_api.into(), method: "create".into() };

    env.drive.fail_next(Method::CreateFolder, other_code);
    let wrong_code = create(&env, t.as_str(), New::Folder).await;
    env.drive.fail_next(Method::CreateFolder, other_api_1002);
    let wrong_api = create(&env, t.as_str(), New::Folder).await;
    env.drive.fail_next(Method::Rename, DriveError::Network("down".into()));
    let network = modify(&env, &a, rename_to("b.txt")).await;

    assert_eq!(wrong_code, Err(api(1000)));
    assert_eq!(wrong_api, Err(CoreError::Api { code: 1002, api: other_api.into() }));
    assert!(matches!(network, Err(CoreError::ServerUnreachable { .. })), "{network:?}");
    assert_eq!(env.drive.calls(Method::Get), 0);
    assert_eq!(env.drive.relogins(), 0);
}

#[tokio::test]
async fn s67_other_task_errors_of_a_move_are_not_asked_about() {
    let (env, t) = env_with_team(Capabilities::default()).await;
    let root = env.my_drive();
    let a = env.drive.add_file(&root, "a.txt", b"a");
    env.list_into_store(&root);

    env.drive.next_outcome(Method::MoveTo, Outcome::Failed(1000));
    let other_code = modify(&env, &a, move_to(&t)).await;
    env.drive.next_outcome(Method::MoveTo, Outcome::FailedWithoutErrors);
    let no_errors = modify(&env, &a, move_to(&t)).await;

    assert_eq!(other_code, Err(api(1000)));
    assert_eq!(no_errors, Err(api(0)));
    assert_eq!(env.drive.calls(Method::Get), 0);
}

#[tokio::test]
async fn s68_a_folder_that_lost_write_permission_after_the_sync_is_permission_denied() {
    let (env, t) = env_with_team(all_but(|_| ())).await;
    let stored = env.store().item(&t).unwrap().unwrap().0;
    env.fake().set_capabilities(&t, no_write());
    env.drive.fail_next(Method::CreateFolder, files_1002("create"));

    let created = create(&env, t.as_str(), New::Folder).await;

    assert_eq!(created, Err(CoreError::PermissionDenied));
    assert_eq!(env.drive.steps(), asked_first(Method::CreateFolder));
    assert!(stored.capabilities.can_write);
    assert_eq!(stored.parent_id.as_str(), ROOT_CONTAINER);
    assert_eq!(env.store().item(&t).unwrap().unwrap().0, stored);
}

#[tokio::test]
async fn s68_a_folder_that_gained_write_permission_after_the_sync_stays_an_api_error() {
    let (env, t) = env_with_team(no_write()).await;
    let stored = env.store().item(&t).unwrap().unwrap().0;
    env.fake().set_capabilities(&t, all_but(|_| ()));
    env.drive.keep_failing(Method::CreateFolder, files_1002("create"));

    let created = create(&env, t.as_str(), New::Folder).await;

    assert_eq!(created, Err(api(1002)));
    assert_eq!(env.drive.steps(), asked_then_resent(Method::CreateFolder));
    assert!(!stored.capabilities.can_write);
    assert_eq!(env.store().item(&t).unwrap().unwrap().0, stored);
}

#[tokio::test]
async fn s68_a_read_only_folder_outside_the_store_is_permission_denied() {
    let env = Env::new();
    let parent = env.fake().create_folder(&env.my_drive(), "parent");
    let folder = env.fake().create_folder(&parent, "F");
    env.fake().set_capabilities(&folder, no_write());
    env.sync().await;
    env.drive.fail_next(Method::CreateFolder, files_1002("create"));

    let created = create(&env, folder.as_str(), New::Folder).await;

    assert_eq!(env.store().item(&folder).unwrap(), None);
    assert_eq!(created, Err(CoreError::PermissionDenied));
    assert_eq!(env.drive.steps(), asked_first(Method::CreateFolder));
}

#[tokio::test]
async fn s69_a_question_that_fails_twice_keeps_the_original_error() {
    let (env, t) = env_with_team(no_write()).await;
    env.drive.keep_failing(Method::CreateFolder, files_1002("create"));
    env.drive.keep_failing(Method::Get, DriveError::Network("down".into()));

    let created = create(&env, t.as_str(), New::Folder).await;

    assert_eq!(created, Err(api(1002)));
    assert_eq!(env.drive.steps(), asked_twice(Method::CreateFolder));
}

#[tokio::test]
async fn s69_a_folder_the_nas_does_not_know_keeps_the_original_error() {
    let (env, _t) = env_with_team(no_write()).await;
    env.drive.keep_failing(Method::CreateFolder, files_1002("create"));

    let created = create(&env, "no-such-folder", New::Folder).await;

    assert_eq!(created, Err(api(1002)));
    assert_eq!(env.drive.steps(), asked_twice(Method::CreateFolder));
}

#[tokio::test]
async fn s69_a_cancel_during_the_question_returns_cancelled_before_any_relogin() {
    let (env, t) = env_with_team(no_write()).await;
    env.drive.fail_next(Method::CreateFolder, files_1002("create"));
    let _never_released = env.drive.hold_next(Method::Get);
    let cancel = token();
    let progress = sink();
    let canceller = async {
        while env.drive.calls(Method::Get) == 0 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };

    let (created, ()) = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(env.core.create_item(t.as_str(), "dir", true, None, 0, progress.as_ref(), &cancel), canceller)
    })
    .await
    .expect("create_item returned within 1 second");

    assert_eq!(created, Err(CoreError::Cancelled));
    assert_eq!(env.drive.steps(), asked_first(Method::CreateFolder));
}

#[tokio::test]
async fn s70_a_refused_delete_is_not_asked_about() {
    let none = Capabilities::default();
    let (env, _t, a) = env_with_team_file(none, none).await;
    env.drive.next_outcome(Method::Delete, Outcome::Failed(1002));

    let deleted = env.core.delete_item(a.as_str(), &token()).await;

    assert_eq!(deleted, Err(api(1002)));
    assert_eq!(env.drive.steps(), [Step::Request(Method::Delete)]);
    assert!(env.store().item(&a).unwrap().is_some());
}

#[tokio::test]
async fn s70_a_move_call_that_fails_itself_keeps_the_old_order_and_is_not_asked_about() {
    let (env, t) = env_with_team(Capabilities::default()).await;
    let root = env.my_drive();
    let m = env.drive.add_file(&root, "m.txt", b"m");
    env.list_into_store(&root);
    env.drive.keep_failing(Method::MoveTo, files_1002("move"));

    let moved = modify(&env, &m, move_to(&t)).await;

    assert_eq!(moved, Err(api(1002)));
    assert_eq!(env.drive.steps(), [Step::Request(Method::MoveTo), Step::Relogin, Step::Request(Method::MoveTo)]);
}

#[tokio::test]
async fn s70_a_refused_new_version_keeps_the_old_order_and_is_not_asked_about() {
    let none = Capabilities::default();
    let (env, _t, a) = env_with_team_file(none, none).await;
    let content = env.local_file("c", b"v2");
    let changes = FpModify { content: true, ..FpModify::default() };
    env.drive.keep_failing(Method::Upload, files_1002("upload"));

    let modified = env.core.modify_item(a.as_str(), &changes, Some(&content), 0, sink().as_ref(), &token()).await;

    assert_eq!(modified, Err(api(1002)));
    let before_the_upload = Step::Request(Method::Get);
    assert_eq!(
        env.drive.steps(),
        [before_the_upload, Step::Request(Method::Upload), Step::Relogin, Step::Request(Method::Upload)]
    );
}

#[tokio::test]
async fn s70_a_refused_move_out_of_a_read_only_folder_asks_only_about_the_destination() {
    let none = Capabilities::default();
    let (env, t, a) = env_with_team_file(none, none).await;
    let root = env.my_drive();
    env.drive.next_outcome(Method::MoveTo, Outcome::Failed(1002));

    let moved = modify(&env, &a, move_to(&root)).await;

    assert_eq!(moved, Err(api(1002)));
    assert_eq!(env.drive.calls(Method::Get), 1);
    assert_eq!(env.fake().item(&a).unwrap().parent_id, t);
}

#[tokio::test]
async fn s71_an_expired_session_on_a_create_or_upload_is_renewed_after_the_question() {
    for new in [New::Folder, New::File] {
        let (env, t) = env_with_team(all_but(|_| ())).await;
        env.drive.fail_next(new.method(), new.refusal());
        env.drive.fail_next(Method::Get, files_1002("get"));

        let created = create(&env, t.as_str(), new).await.unwrap();

        assert_eq!(env.drive.steps(), asked_then_resent(new.method()));
        let stored: Vec<String> = env.store().children(&t).unwrap().unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(stored, [created.name]);
    }
}

#[tokio::test]
async fn s71_an_expired_session_on_a_rename_is_renewed_after_the_question() {
    let (env, _t, a) = env_with_team_file(all_but(|_| ()), all_but(|_| ())).await;
    env.drive.fail_next(Method::Rename, files_1002("update"));
    env.drive.fail_next(Method::Get, files_1002("get"));

    modify(&env, &a, rename_to("b.txt")).await.unwrap();

    let read_back = Step::Request(Method::Get);
    assert_eq!(env.drive.steps(), [asked_then_resent(Method::Rename), vec![read_back]].concat());
    assert_eq!(stored_name(&env, &a), Some("b.txt".to_owned()));
}

#[tokio::test]
async fn s72_an_expired_session_on_a_read_only_folder_is_asked_again_after_the_resend() {
    let (env, t) = env_with_team(no_write()).await;
    env.drive.keep_failing(Method::CreateFolder, files_1002("create"));
    env.drive.fail_next(Method::Get, files_1002("get"));

    let created = create(&env, t.as_str(), New::Folder).await;

    assert_eq!(created, Err(CoreError::PermissionDenied));
    assert_eq!(env.drive.steps(), asked_twice(Method::CreateFolder));
}

#[tokio::test]
async fn s73_another_error_of_the_resend_is_returned_without_a_second_question() {
    let (env, t) = env_with_team(all_but(|_| ())).await;
    env.drive.fail_next(Method::CreateFolder, files_1002("create"));
    env.drive
        .fail_next(Method::CreateFolder, DriveError::Api { code: 1000, api: FILES.into(), method: "create".into() });

    let created = create(&env, t.as_str(), New::Folder).await;

    assert_eq!(created, Err(api(1000)));
    assert_eq!(env.drive.steps(), asked_then_resent(Method::CreateFolder));
}

#[tokio::test]
async fn s74_the_answer_of_a_run_on_a_replaced_session_is_not_reused() {
    for new in [New::Folder, New::File] {
        let (env, t) = env_with_team(all_but(|_| ())).await;
        env.drive.fail_next(new.method(), new.refusal());
        env.drive.fail_next(new.method(), DriveError::SessionExpired);
        env.drive.keep_failing(new.method(), new.refusal());
        env.drive.pass_next(Method::Get);
        env.drive.fail_next(Method::Get, files_1002("get"));

        let created = create(&env, t.as_str(), new).await;

        assert_eq!(created, Err(api(1002)));
        let first_run = asked_then_resent(new.method());
        let second_run = asked_twice(new.method());
        assert_eq!(env.drive.steps(), [first_run, second_run].concat());
        assert_eq!(env.login.logins(), 2);
    }
}

#[tokio::test]
async fn s75_a_write_that_succeeds_is_not_asked_about() {
    let (env, t, a) = env_with_team_file(all_but(|_| ()), all_but(|_| ())).await;

    create(&env, t.as_str(), New::Folder).await.unwrap();
    create(&env, t.as_str(), New::File).await.unwrap();
    modify(&env, &a, rename_to("b.txt")).await.unwrap();

    let read_back = Step::Request(Method::Get);
    assert_eq!(
        env.drive.steps(),
        [Step::Request(Method::CreateFolder), Step::Request(Method::Upload), Step::Request(Method::Rename), read_back]
    );
}

#[tokio::test]
async fn s76_a_read_keeps_the_old_order() {
    let env = Env::new();
    let file = env.drive.add_file(&env.my_drive(), "a.txt", b"a");
    env.drive.fail_next(Method::Get, files_1002("get"));

    let item = env.core.item(file.as_str()).await.unwrap();

    assert_eq!(item.id, file.to_string());
    assert_eq!(env.drive.steps(), [Step::Request(Method::Get), Step::Relogin, Step::Request(Method::Get)]);
}
