use drive_model::{DriveError, FileId, TaskError, TaskOutcome, TaskTarget};
use serde::Deserialize;
use serde_json::Value;

use crate::api_info::{Endpoint, FILES_DELETE, FILES_MOVE, TASKS_GET};
use crate::client::DriveClient;
use crate::error::unexpected;
use crate::files::id_path;
use crate::raw::json_string;

/// `move` keeps `file_id` only with `autorename` (or without `conflict_action`); `stop` gives the
/// item a new `file_id` (live-probe §7.3a). With a name clash, the NAS renames the item; the new
/// name is in `TaskTarget.name` (spec 2611.0004).
const MOVE_CONFLICT_ACTION: &str = "autorename";

#[derive(Deserialize)]
struct Started {
    async_task_id: String,
}

#[derive(Deserialize)]
struct WireTask {
    status: String,
    #[serde(default)]
    result: WireResult,
}

#[derive(Deserialize, Default)]
struct WireResult {
    #[serde(default)]
    errors: Option<Vec<WireTaskError>>,
    #[serde(default)]
    targets: Option<Vec<WireTarget>>,
}

#[derive(Deserialize)]
struct WireTaskError {
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct WireTarget {
    file_id: String,
    parent_id: String,
    name: String,
    path: String,
}

impl DriveClient {
    pub(crate) async fn move_impl(&self, id: &FileId, new_parent: &FileId) -> Result<TaskOutcome, DriveError> {
        let params = [
            ("files", files_param(id)),
            ("to_parent_folder", json_string(&id_path(new_parent))),
            ("conflict_action", json_string(MOVE_CONFLICT_ACTION)),
        ];
        self.run_task(FILES_MOVE, &params).await
    }

    pub(crate) async fn delete_impl(&self, id: &FileId) -> Result<TaskOutcome, DriveError> {
        let params = [("files", files_param(id)), ("permanent", "false".to_owned())];
        self.run_task(FILES_DELETE, &params).await
    }

    async fn run_task(&self, endpoint: Endpoint, params: &[(&str, String)]) -> Result<TaskOutcome, DriveError> {
        let started: Started = serde_json::from_value(self.session.control(endpoint, params).await?)
            .map_err(|e| unexpected(endpoint, e))?;
        Ok(self.poll(&started.async_task_id).await)
    }

    /// Only `Tasks get` for our own task id; never `Tasks list` (live-probe §4).
    async fn poll(&self, task_id: &str) -> TaskOutcome {
        let started = self.clock.now();
        let params = [("task_id", json_string(task_id))];
        loop {
            match self.session.control(TASKS_GET, &params).await {
                Ok(value) => {
                    if let Some(outcome) = finished(value) {
                        return outcome;
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "Tasks get failed after the NAS accepted the task; outcome unknown");
                    return TaskOutcome::Unknown;
                }
            }
            let elapsed = self.clock.now().duration_since(started);
            if elapsed + self.cfg.task_poll_interval > self.cfg.task_max_wait {
                return TaskOutcome::Unknown;
            }
            self.clock.sleep(self.cfg.task_poll_interval).await;
        }
    }
}

fn files_param(id: &FileId) -> String {
    Value::Array(vec![Value::String(id_path(id))]).to_string()
}

fn finished(value: Value) -> Option<TaskOutcome> {
    let task: WireTask = match serde_json::from_value(value) {
        Ok(task) => task,
        Err(e) => {
            tracing::warn!(error = %e, "unreadable Tasks get response; result unknown");
            return Some(TaskOutcome::Unknown);
        }
    };
    if task.status != "finished" {
        return None;
    }
    let errors = task.result.errors.unwrap_or_default();
    if !errors.is_empty() {
        let errors = errors.into_iter().map(|e| TaskError { code: e.code, message: e.message }).collect();
        return Some(TaskOutcome::Failed { errors });
    }
    let targets = task
        .result
        .targets
        .unwrap_or_default()
        .into_iter()
        .map(|t| TaskTarget {
            file_id: FileId::from(t.file_id),
            parent_id: FileId::from(t.parent_id),
            name: t.name,
            path: t.path,
        })
        .collect();
    Some(TaskOutcome::Succeeded { targets })
}
