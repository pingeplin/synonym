use std::time::Duration;

use drive_model::{DriveWrite, FileId, TaskError, TaskOutcome, TaskTarget};
use syno_drive::DriveConfig;

use crate::mock_nas::{FILES, TASKS, TaskPlan};
use crate::support::env;

fn times(requests: &[crate::mock_nas::Recorded]) -> Vec<Duration> {
    requests.iter().map(|r| r.at).collect()
}

#[tokio::test]
async fn s10_move_polls_its_own_task_until_finished() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "a.txt", vec![1], 1);
    let dest = env.nas.add_folder(&root, "dest");
    {
        let mut s = env.nas.state();
        s.next_task = 6;
        s.next_task_plan = TaskPlan::Finish { in_progress: 2 };
    }
    let client = env.client().await;

    let outcome = client.move_to(&FileId::from(file.clone()), &FileId::from(dest.clone())).await.unwrap();

    assert_eq!(
        outcome,
        TaskOutcome::Succeeded {
            targets: vec![TaskTarget {
                file_id: file.clone().into(),
                parent_id: dest.clone().into(),
                name: "a.txt".into(),
                path: "/dest/a.txt".into()
            }]
        }
    );
    let polls = env.nas.requests_to(TASKS, "get");
    assert_eq!(polls.len(), 3);
    assert!(polls.iter().all(|r| r.param("task_id") == "\"task-7\""));
    let at = times(&polls);
    assert_eq!([at[1] - at[0], at[2] - at[1]], [Duration::from_secs(1); 2]);
    let request = &env.nas.requests_to(FILES, "move")[0];
    assert_eq!(request.param("files"), format!("[\"id:{file}\"]"));
    assert_eq!(request.param("to_parent_folder"), format!("\"id:{dest}\""));
}

#[tokio::test]
async fn s45_move_into_a_name_clash_keeps_file_id_and_reports_the_nas_name() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "same.txt", vec![1], 1);
    let dest = env.nas.add_folder(&root, "dest");
    env.nas.add_file(&dest, "same.txt", vec![2], 1);
    let client = env.client().await;

    let outcome = client.move_to(&FileId::from(file.clone()), &FileId::from(dest.clone())).await.unwrap();

    let TaskOutcome::Succeeded { targets } = outcome else { panic!("{outcome:?}") };
    assert_eq!(targets[0].file_id.as_str(), file);
    assert_eq!(targets[0].name, "same (1).txt");
    assert_eq!(env.nas.requests_to(FILES, "move")[0].param("conflict_action"), "\"autorename\"");
    assert_eq!(env.nas.child(&dest, "same (1).txt").as_deref(), Some(file.as_str()));
}

#[tokio::test]
async fn s11_delete_moves_to_the_recycle_bin() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "a.txt", vec![1], 1);
    env.nas.state().next_task = 7;
    let client = env.client().await;

    let outcome = client.delete(&FileId::from(file.clone())).await.unwrap();

    assert_eq!(outcome, TaskOutcome::Succeeded { targets: vec![] });
    let request = &env.nas.requests_to(FILES, "delete")[0];
    assert_eq!(request.param("permanent"), "false");
    assert_eq!(env.nas.requests_to(TASKS, "get")[0].param("task_id"), "\"task-8\"");
    assert!(env.nas.state().tree.nodes[&file].removed);
}

#[tokio::test]
async fn s24_failed_task_reports_its_errors() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "a.txt", vec![1], 1);
    let dest = env.nas.add_folder(&root, "dest");
    env.nas.state().next_task_plan = TaskPlan::Conflict;
    let client = env.client().await;

    let outcome = client.move_to(&FileId::from(file), &FileId::from(dest)).await.unwrap();

    assert_eq!(
        outcome,
        TaskOutcome::Failed { errors: vec![TaskError { code: 1022, message: "file operation is stopped".into() }] }
    );
}

#[tokio::test]
async fn s24_result_taken_by_another_client_is_unknown() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "a.txt", vec![1], 1);
    let dest = env.nas.add_folder(&root, "dest");
    env.nas.state().next_task_plan = TaskPlan::TakenByOther;
    let client = env.client().await;

    let outcome = client.move_to(&FileId::from(file), &FileId::from(dest)).await.unwrap();

    assert_eq!(outcome, TaskOutcome::Unknown);
    assert_eq!(env.nas.requests_to(TASKS, "get").len(), 1);
}

#[tokio::test]
async fn s24_task_that_never_finishes_is_unknown_after_task_max_wait() {
    let env = env().await;
    let root = env.nas.my_drive();
    let file = env.nas.add_file(&root, "a.txt", vec![1], 1);
    let dest = env.nas.add_folder(&root, "dest");
    env.nas.state().next_task_plan = TaskPlan::Never;
    let client =
        env.client_with(DriveConfig { task_max_wait: Duration::from_secs(600), ..DriveConfig::default() }).await;

    let outcome = client.move_to(&FileId::from(file), &FileId::from(dest)).await.unwrap();

    assert_eq!(outcome, TaskOutcome::Unknown);
    let at = times(&env.nas.requests_to(TASKS, "get"));
    let last = *at.last().unwrap() - at[0];
    assert!(last <= Duration::from_secs(600) && last >= Duration::from_secs(599), "last poll at {last:?}");
}

#[tokio::test]
async fn s24_broken_task_poll_is_unknown_and_reported() {
    let env = env().await;
    let file = env.nas.add_file(&env.nas.my_drive(), "a.txt", vec![1], 1);
    let client = env.client().await;
    env.transport.reset_counts();
    env.nas.state().faults.drop_next = Some((TASKS, "get"));

    let outcome = client.delete(&FileId::from(file)).await;

    assert_eq!(outcome, Ok(TaskOutcome::Unknown));
    assert_eq!(env.transport.counts().1, 1);
}
