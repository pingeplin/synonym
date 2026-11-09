use crate::FileId;

/// One entry of `Tasks get` `result.targets` (live-probe §7.1). `name` shows an automatic rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskTarget {
    pub file_id: FileId,
    pub parent_id: FileId,
    pub name: String,
    pub path: String,
}

/// One entry of `Tasks get` `result.errors`, for example code 1022.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Succeeded {
        targets: Vec<TaskTarget>,
    },
    Failed {
        errors: Vec<TaskError>,
    },
    /// The result was read by another client (1000), polling passed `task_max_wait`,
    /// or polling hit a network error. The operation may have completed.
    Unknown,
}
