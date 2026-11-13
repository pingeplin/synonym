//! NAS state. Response shapes come from `tests/fixtures/` (captured in live-probe §7).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const FILE_TEMPLATE: &str = include_str!("../fixtures/files_get_file.json");
pub const LOGIN_TEMPLATE: &str = include_str!("../fixtures/login.json");
/// The `SYNO.SynologyDrive.Info` entry (path, version range) is assumed, not captured (spec 2611.0004).
pub const API_INFO: &str = include_str!("../fixtures/api_info.json");
/// The home entry of `Info quota` v2 as measured on 2026-11-13; `name` is a placeholder.
pub const INFO_QUOTA: &str = include_str!("../fixtures/info_quota.json");
pub const TASK_IN_PROGRESS: &str = include_str!("../fixtures/tasks_get_move_in_progress.json");
pub const TASK_MOVE_FINISHED: &str = include_str!("../fixtures/tasks_get_move_finished.json");
pub const TASK_MOVE_CONFLICT: &str = include_str!("../fixtures/tasks_get_move_conflict_finished.json");
pub const TASK_DELETE_FINISHED: &str = include_str!("../fixtures/tasks_get_delete_finished.json");
pub const TEAM_FOLDER_TEMPLATE: &str = include_str!("../fixtures/teamfolders_list.json");

/// Measured lock after an interrupted upload request: about 10 minutes (large-upload.md §3.4).
pub const DEFAULT_LOCK: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
pub struct Node {
    pub parent: String,
    pub name: String,
    pub folder: bool,
    pub content: Vec<u8>,
    pub change_id: u64,
    pub modified_time: i64,
    pub removed: bool,
    pub revisions: u64,
    /// Overrides the fixture `capabilities` when set.
    pub capabilities: Option<Value>,
}

#[derive(Debug, Default)]
pub struct TmpFile {
    pub data: Vec<u8>,
    pub locked_until: Option<Instant>,
    pub in_flight: bool,
}

#[derive(Debug, Clone)]
pub enum TaskPlan {
    /// `in_progress` this many times, then `finished` with the operation's result.
    Finish { in_progress: u32 },
    /// Never leaves `in_progress`.
    Never,
    /// Another client of the account already read the result: the first `Tasks get` is 1000 (live-probe §4).
    TakenByOther,
    /// The operation is not applied; the task finishes with the measured 1022 result (live-probe §4, §7.1).
    Conflict,
}

#[derive(Debug)]
pub struct Task {
    pub plan: TaskPlan,
    pub polls: u32,
    pub result: Value,
    pub delivered: bool,
}

pub struct Tree {
    pub nodes: HashMap<String, Node>,
    pub my_drive: String,
    pub team_folders: Vec<String>,
    next_id: u64,
    counter: u64,
}

impl Tree {
    pub fn new() -> Self {
        let mut tree =
            Tree { nodes: HashMap::new(), my_drive: String::new(), team_folders: Vec::new(), next_id: 500, counter: 1 };
        tree.my_drive = tree.insert("0", "", true, Vec::new(), 0);
        tree
    }

    pub fn new_id(&mut self) -> String {
        self.next_id += 1;
        format!("{}", 900_000_000_000_000_000u64 + self.next_id)
    }

    pub fn insert(&mut self, parent: &str, name: &str, folder: bool, content: Vec<u8>, modified_time: i64) -> String {
        let id = self.new_id();
        self.counter += 1;
        let node = Node {
            parent: parent.to_owned(),
            name: name.to_owned(),
            folder,
            content,
            change_id: self.counter,
            modified_time,
            removed: false,
            revisions: 1,
            capabilities: None,
        };
        self.nodes.insert(id.clone(), node);
        self.touch_ancestors(parent);
        id
    }

    pub fn add_team_folder(&mut self, name: &str) -> String {
        let id = self.insert("0", name, true, Vec::new(), 0);
        self.team_folders.push(id.clone());
        id
    }

    /// The account loses one capability of `id` (for example `can_write`); `get` reports it.
    pub fn deny(&mut self, id: &str, flag: &str) {
        let mut capabilities = self.item_json(id)["capabilities"].take();
        capabilities[flag] = json!(false);
        self.nodes.get_mut(id).unwrap().capabilities = Some(capabilities);
    }

    pub fn allows(&self, id: &str, flag: &str) -> bool {
        self.item_json(id)["capabilities"][flag].as_bool().unwrap_or(false)
    }

    /// Every change raises `change_id` on the whole path to the root (live-probe §1).
    pub fn touch(&mut self, id: &str) {
        self.counter += 1;
        let counter = self.counter;
        if let Some(n) = self.nodes.get_mut(id) {
            n.change_id = counter;
        }
        let parent = self.nodes.get(id).map(|n| n.parent.clone()).unwrap_or_default();
        self.touch_ancestors(&parent);
    }

    fn touch_ancestors(&mut self, start: &str) {
        let counter = self.counter;
        let mut current = start.to_owned();
        while let Some(n) = self.nodes.get_mut(&current) {
            n.change_id = counter;
            current = n.parent.clone();
        }
    }

    /// Path below the view root, like `Tasks get` `targets[].path` (`/hm-test-…/sub/y.txt`, live-probe §7.1).
    pub fn view_path(&self, id: &str) -> String {
        let mut names = Vec::new();
        let mut current = id;
        while let Some(n) = self.nodes.get(current).filter(|n| n.parent != "0") {
            names.push(n.name.as_str());
            current = &n.parent;
        }
        names.iter().rev().fold(String::new(), |path, name| format!("{path}/{name}"))
    }

    pub fn live_children(&self, parent: &str) -> Vec<String> {
        let mut ids: Vec<String> = self
            .nodes
            .iter()
            .filter(|(_, n)| n.parent == parent && !n.removed && parent != "0")
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort_by(|a, b| self.nodes[a].name.cmp(&self.nodes[b].name));
        ids
    }

    pub fn child(&self, parent: &str, name: &str) -> Option<String> {
        self.live_children(parent).into_iter().find(|id| self.nodes[id].name == name)
    }

    /// `id:<id>` finds removed items too; any path form does not (live-probe §7.3c).
    pub fn resolve(&self, path: &str) -> Option<String> {
        if let Some(rest) = path.strip_prefix("id:") {
            return match rest.split_once('/') {
                None => self.nodes.contains_key(rest).then(|| rest.to_owned()),
                Some((parent, name)) => {
                    let parent = self.nodes.get(parent).filter(|n| !n.removed).map(|_| parent)?;
                    self.child(parent, name)
                }
            };
        }
        let rest = path.strip_prefix("/mydrive")?;
        rest.split('/').filter(|s| !s.is_empty()).try_fold(self.my_drive.clone(), |at, name| self.child(&at, name))
    }

    pub fn item_json(&self, id: &str) -> Value {
        let n = &self.nodes[id];
        let mut item: Value = serde_json::from_str(FILE_TEMPLATE).unwrap();
        item["file_id"] = json!(id);
        item["parent_id"] = json!(n.parent);
        item["name"] = json!(n.name);
        item["type"] = json!(if n.folder { "dir" } else { "file" });
        item["content_type"] = json!(if n.folder { "dir" } else { "document" });
        item["size"] = json!(n.content.len());
        item["hash"] = json!(if n.folder { String::new() } else { content_hash(&n.content) });
        item["change_id"] = json!(n.change_id);
        item["modified_time"] = json!(n.modified_time);
        item["removed"] = json!(n.removed);
        item["revisions"] = json!(n.revisions);
        if let Some(capabilities) = &n.capabilities {
            item["capabilities"] = capabilities.clone();
        }
        item
    }

    pub fn remove(&mut self, id: &str) {
        let children: Vec<String> = self.nodes.iter().filter(|(_, n)| n.parent == id).map(|(c, _)| c.clone()).collect();
        for child in children {
            self.remove(&child);
        }
        if let Some(n) = self.nodes.get_mut(id) {
            n.removed = true;
        }
        self.touch(id);
    }

    /// `autorename` keeps `file_id` and renames on a clash; `stop` re-creates the item and its
    /// children under new ids, or fails with 1022 on a clash (live-probe §4, §7.3a).
    pub fn move_item(&mut self, id: &str, to: &str, conflict_action: &str) -> Result<String, Value> {
        let name = self.nodes[id].name.clone();
        let clash = self.child(to, &name).is_some();
        match conflict_action {
            "autorename" => {
                let name = if clash { renamed(&name) } else { name };
                let from = self.nodes[id].parent.clone();
                let n = self.nodes.get_mut(id).unwrap();
                n.parent = to.to_owned();
                n.name = name;
                self.touch(&from);
                self.touch(id);
                Ok(id.to_owned())
            }
            "stop" if clash => Err(json!({"code": 1022, "message": "file operation is stopped"})),
            "stop" => {
                let new_id = self.copy_under(id, to);
                let old = self.descendants_of(id);
                self.nodes.retain(|k, _| !old.contains(k));
                Ok(new_id)
            }
            other => panic!("mock: conflict_action {other:?} has no measured behavior"),
        }
    }

    fn descendants_of(&self, id: &str) -> HashSet<String> {
        let mut out = HashSet::from([id.to_owned()]);
        loop {
            let more: Vec<String> = self
                .nodes
                .iter()
                .filter(|(k, n)| out.contains(&n.parent) && !out.contains(*k))
                .map(|(k, _)| k.clone())
                .collect();
            if more.is_empty() {
                return out;
            }
            out.extend(more);
        }
    }

    fn copy_under(&mut self, id: &str, to: &str) -> String {
        let n = self.nodes[id].clone();
        let new_id = self.insert(to, &n.name, n.folder, n.content.clone(), n.modified_time);
        let children: Vec<String> = self.nodes.iter().filter(|(_, c)| c.parent == id).map(|(k, _)| k.clone()).collect();
        for child in children {
            self.copy_under(&child, &new_id);
        }
        new_id
    }
}

fn renamed(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem} (1).{ext}"),
        None => format!("{name} (1)"),
    }
}

/// Stand-in for the NAS `hash`, which is content-only but not MD5 (large-upload.md §3.6).
pub fn content_hash(content: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    h.write(content);
    format!("{:016x}{:016x}", h.finish(), content.len())
}

pub fn task_result(template: &str, task_id: &str, targets: Option<Vec<Value>>, errors: Option<Vec<Value>>) -> Value {
    let mut v: Value = serde_json::from_str(template).unwrap();
    v["task_id"] = json!(task_id);
    if let Some(t) = targets {
        v["result"]["targets"] = json!(t);
    }
    if let Some(e) = errors {
        v["result"]["errors"] = json!(e);
    }
    v
}
