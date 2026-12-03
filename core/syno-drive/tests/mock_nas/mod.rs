//! Local mock of the measured NAS behavior (spec 2611.0004 "For the Implementing Agent").
//! It must not be more lenient than the real NAS; it may be stricter (quoted multipart values).

pub mod clock;
mod multipart;
pub mod state;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub use clock::TestClock;
pub use state::{DEFAULT_LOCK, TaskPlan, Tree};
use state::{Task, TmpFile};

type Body = BoxBody<Bytes, std::io::Error>;

/// Returned by a handler to close the connection without a response.
#[derive(Debug)]
pub struct Dropped;

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("mock dropped the connection")
    }
}

impl std::error::Error for Dropped {}

#[derive(Debug, Clone, Default)]
pub struct Recorded {
    pub api: String,
    pub method: String,
    pub version: String,
    pub http_method: String,
    pub url: String,
    pub body: String,
    pub params: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub port: u16,
    pub listener: usize,
    pub at: Duration,
    /// Bytes of the multipart `file` part that arrived.
    pub file_len: Option<usize>,
}

impl Recorded {
    pub fn is(&self, api: &str, method: &str) -> bool {
        self.api == api && self.method == method
    }

    pub fn is_upload_query(&self) -> bool {
        self.is(FILES, "upload") && self.file_len == Some(0) && self.header("x-file-chunk-end") == "false"
    }

    pub fn is_upload_data(&self) -> bool {
        self.is(FILES, "upload") && !self.is_upload_query()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }

    pub fn param(&self, name: &str) -> &str {
        self.params.get(name).map_or("", String::as_str)
    }
}

#[derive(Debug, Clone)]
pub struct UploadDrop {
    /// 1-based index among upload requests that carry file bytes.
    pub data_request: usize,
    pub after_bytes: usize,
    pub lock: Duration,
}

#[derive(Debug, Default)]
pub struct Faults {
    pub api_error: Option<(&'static str, &'static str, i64)>,
    pub drop_next: Option<(&'static str, &'static str)>,
    pub upload_drop: Option<UploadDrop>,
    pub lose_final_response: bool,
    pub clock_per_chunk: Option<Duration>,
    pub throttle_upload_bytes_per_sec: Option<u64>,
    /// Close the download connection after this many bytes, this many times.
    pub download_drop: Option<(usize, usize)>,
    /// Not NAS behavior (the NAS answers 206): a proxy that ignores `Range` ("Ignored Range restarts the download from zero").
    pub ignore_range: bool,
    /// Auth codes from the DSM Login guide [L]; not measured.
    pub login_error: Option<i64>,
    /// Every session ends just before this upload request (1-based, queries included).
    pub expire_sessions_at_upload: Option<usize>,
    /// Every session ends just before the next request to this API and method.
    pub expire_sessions_before: Option<(&'static str, &'static str)>,
    /// Not NAS behavior: a proxy page with this HTTP status instead of the next download, this many times.
    pub download_status: Option<(u16, usize)>,
    /// Every upload request from this one on (1-based, queries included) is answered 1002 although
    /// the session is valid. Measured only for the last slice of a 1 KB file into a read-only
    /// folder (nas-error-codes.md §3.2); the other positions are assumed.
    pub refuse_uploads_from: Option<usize>,
}

pub struct State {
    pub tree: Tree,
    pub api_info: Value,
    /// `data` of `Info quota`.
    pub quota: Value,
    pub sessions: HashMap<String, String>,
    pub logins: Vec<HashMap<String, String>>,
    /// Every session is answered as logged out ("Expired session signs in again once").
    pub reject_sessions: bool,
    pub tmp: HashMap<String, TmpFile>,
    pub tasks: HashMap<String, Task>,
    pub next_task_plan: TaskPlan,
    pub requests: Vec<Recorded>,
    pub violations: Vec<String>,
    pub faults: Faults,
    pub did: String,
    pub account: String,
    pub password: String,
    next_session: u64,
    pub next_task: u64,
    data_requests: usize,
    upload_requests: usize,
}

pub const FILES: &str = "SYNO.SynologyDrive.Files";
/// Measured for `create`, `update` and the last slice of `upload` without the permission, and for
/// a rename to one of `UNCLASSIFIED_NAMES` (nas-error-codes.md §3.2, §2.3). The state of the
/// temporary file after a refused last slice is not measured; the mock keeps it.
const WRITE_REFUSED: i64 = 1002;
const UNCLASSIFIED_NAMES: [&str; 3] = ["\\", ".", ".."];
pub const TASKS: &str = "SYNO.SynologyDrive.Tasks";
pub const TEAM_FOLDERS: &str = "SYNO.SynologyDrive.TeamFolders";
pub const AUTH: &str = "SYNO.API.Auth";
pub const INFO: &str = "SYNO.SynologyDrive.Info";
const ERROR_TEMPLATE: &str = include_str!("../fixtures/error_envelope.json");

pub struct MockNas {
    pub clock: Arc<TestClock>,
    state: Arc<Mutex<State>>,
    addrs: Vec<SocketAddr>,
}

impl MockNas {
    pub async fn start(clock: Arc<TestClock>) -> Self {
        let state = State {
            tree: Tree::new(),
            api_info: serde_json::from_str(state::API_INFO).unwrap(),
            quota: serde_json::from_str(state::INFO_QUOTA).unwrap(),
            sessions: HashMap::new(),
            logins: Vec::new(),
            reject_sessions: false,
            tmp: HashMap::new(),
            tasks: HashMap::new(),
            next_task_plan: TaskPlan::Finish { in_progress: 0 },
            requests: Vec::new(),
            violations: Vec::new(),
            faults: Faults::default(),
            did: "mock-device-id".into(),
            account: String::new(),
            password: String::new(),
            next_session: 0,
            next_task: 0,
            data_requests: 0,
            upload_requests: 0,
        };
        let mut nas = MockNas { clock, state: Arc::new(Mutex::new(state)), addrs: Vec::new() };
        nas.add_listener().await;
        nas
    }

    /// Another address served by the same NAS state ("New address keeps the same session").
    pub async fn add_listener(&mut self) -> url::Url {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let index = self.addrs.len();
        self.addrs.push(addr);
        let (state, clock) = (self.state.clone(), self.clock.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = listener.accept().await else { return };
                let (state, clock) = (state.clone(), clock.clone());
                tokio::spawn(async move {
                    let service = service_fn(move |req| {
                        let ctx =
                            Ctx { state: state.clone(), clock: clock.clone(), port: peer.port(), listener: index };
                        async move { ctx.handle(req).await }
                    });
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
                });
            }
        });
        self.url(index)
    }

    pub fn url(&self, index: usize) -> url::Url {
        url::Url::parse(&format!("http://{}/", self.addrs[index])).unwrap()
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.state().requests.clone()
    }

    pub fn requests_to(&self, api: &str, method: &str) -> Vec<Recorded> {
        self.requests().into_iter().filter(|r| r.is(api, method)).collect()
    }

    pub fn my_drive(&self) -> String {
        self.state().tree.my_drive.clone()
    }

    pub fn add_folder(&self, parent: &str, name: &str) -> String {
        self.state().tree.insert(parent, name, true, Vec::new(), 0)
    }

    pub fn add_file(&self, parent: &str, name: &str, content: Vec<u8>, modified_time: i64) -> String {
        self.state().tree.insert(parent, name, false, content, modified_time)
    }

    pub fn content(&self, id: &str) -> Vec<u8> {
        self.state().tree.nodes[id].content.clone()
    }

    pub fn child(&self, parent: &str, name: &str) -> Option<String> {
        self.state().tree.child(parent, name)
    }

    pub fn tmp_data(&self, tmp_id: &str) -> Option<Vec<u8>> {
        self.state().tmp.get(tmp_id).map(|t| t.data.clone())
    }

    pub fn preload_tmp(&self, tmp_id: &str, data: Vec<u8>, locked_for: Option<Duration>) {
        let locked_until = locked_for.map(|d| self.clock_now() + d);
        self.state().tmp.insert(tmp_id.to_owned(), TmpFile { data, locked_until, in_flight: false });
    }

    fn clock_now(&self) -> std::time::Instant {
        syno_drive::Clock::now(&*self.clock)
    }
}

impl Drop for MockNas {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let state = self.state.lock().unwrap();
        assert!(state.violations.is_empty(), "mock NAS saw protocol violations: {:?}", state.violations);
        assert!(
            !state.requests.iter().any(|r| r.is(TASKS, "list")),
            "the client called Tasks list, which steals other clients' results (live-probe §4)"
        );
    }
}

struct Ctx {
    state: Arc<Mutex<State>>,
    clock: Arc<TestClock>,
    port: u16,
    listener: usize,
}

fn envelope_ok(data: Value) -> Response<Body> {
    json_response(StatusCode::OK, json!({"data": data, "success": true}))
}

fn envelope_err(code: i64) -> Response<Body> {
    let mut v: Value = serde_json::from_str(ERROR_TEMPLATE).unwrap();
    v["error"]["code"] = json!(code);
    json_response(StatusCode::OK, v)
}

fn json_response(status: StatusCode, v: Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("content-type", "application/json; charset=\"UTF-8\"")
        .body(full(v.to_string()))
        .unwrap()
}

fn full(b: impl Into<Bytes>) -> Body {
    Full::new(b.into()).map_err(|e: Infallible| match e {}).boxed()
}

fn parse_pairs(s: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(s.as_bytes()).into_owned().collect()
}

fn json_str(raw: &str) -> Option<String> {
    serde_json::from_str::<String>(raw).ok()
}

impl Ctx {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn now(&self) -> std::time::Instant {
        syno_drive::Clock::now(&*self.clock)
    }

    async fn handle(self, req: Request<Incoming>) -> Result<Response<Body>, Dropped> {
        let url = req.uri().to_string();
        let query = parse_pairs(req.uri().query().unwrap_or(""));
        let headers: HashMap<String, String> =
            req.headers().iter().map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned())).collect();
        let mut rec = Recorded {
            http_method: req.method().to_string(),
            url: url.clone(),
            headers,
            port: self.port,
            listener: self.listener,
            at: self.clock.elapsed(),
            ..Recorded::default()
        };
        if req.uri().path().ends_with("query.cgi") {
            rec.api = query.get("api").cloned().unwrap_or_default();
            let info = self.state().api_info.clone();
            self.state().requests.push(rec);
            return Ok(envelope_ok(info));
        }
        let is_multipart = rec.header("content-type").starts_with("multipart/form-data");
        if is_multipart {
            rec.params = query;
            return self.upload(rec, req.into_body()).await;
        }
        let body = req.into_body().collect().await.map_err(|_| Dropped)?.to_bytes();
        rec.body = String::from_utf8_lossy(&body).into_owned();
        let mut params = parse_pairs(&rec.body);
        params.extend(query);
        rec.api = params.get("api").cloned().unwrap_or_default();
        rec.method = params.get("method").cloned().unwrap_or_default();
        rec.version = params.get("version").cloned().unwrap_or_default();
        rec.params = params;
        self.state().requests.push(rec.clone());
        self.dispatch(rec).await
    }

    fn take_fault(&self, rec: &Recorded) -> Option<Result<Response<Body>, Dropped>> {
        let mut s = self.state();
        if s.faults.drop_next.is_some_and(|(api, method)| rec.is(api, method)) {
            s.faults.drop_next = None;
            return Some(Err(Dropped));
        }
        if let Some((_, _, code)) = s.faults.api_error.filter(|(api, method, _)| rec.is(api, method)) {
            s.faults.api_error = None;
            return Some(Ok(envelope_err(code)));
        }
        None
    }

    /// Codes for a session the NAS does not know, measured in live-probe §7.3b for Files get/list (1002),
    /// TeamFolders list (105) and Tasks get (1000). Other Files methods are assumed to answer like get/list.
    fn session_error(&self, rec: &Recorded) -> Option<i64> {
        let s = self.state();
        let valid = !s.reject_sessions
            && s.sessions.get(rec.param("_sid")).is_some_and(|token| token == rec.header("x-syno-token"));
        if valid {
            return None;
        }
        Some(match rec.api.as_str() {
            TEAM_FOLDERS => 105,
            TASKS => 1000,
            _ => 1002,
        })
    }

    async fn dispatch(&self, rec: Recorded) -> Result<Response<Body>, Dropped> {
        if let Some(fault) = self.take_fault(&rec) {
            return fault;
        }
        if rec.api == AUTH {
            return Ok(self.auth(&rec));
        }
        {
            let mut s = self.state();
            if s.faults.expire_sessions_before.is_some_and(|(api, method)| rec.is(api, method)) {
                s.faults.expire_sessions_before = None;
                s.sessions.clear();
            }
        }
        if let Some(code) = self.session_error(&rec) {
            return Ok(envelope_err(code));
        }
        match (rec.api.as_str(), rec.method.as_str()) {
            (FILES, "get") => Ok(self.files_get(&rec)),
            (FILES, "list") => Ok(self.files_list(&rec)),
            (FILES, "create") => Ok(self.files_create(&rec)),
            (FILES, "update") => Ok(self.files_update(&rec)),
            (FILES, "move") | (FILES, "delete") => Ok(self.start_task(&rec)),
            (FILES, "download") => self.download(&rec),
            (TASKS, "get") => Ok(self.tasks_get(&rec)),
            (TEAM_FOLDERS, "list") => Ok(self.team_folders(&rec)),
            (TASKS, "list") => Ok(envelope_ok(json!({"items": [], "total": 0}))),
            (INFO, _) => Ok(self.info(&rec)),
            _ => {
                self.state().violations.push(format!("unknown request {} {}", rec.api, rec.method));
                Ok(envelope_err(102))
            }
        }
    }

    fn auth(&self, rec: &Recorded) -> Response<Body> {
        let mut s = self.state();
        match rec.method.as_str() {
            "login" => {
                if rec.http_method != "POST" {
                    s.violations.push("login must be POST".into());
                }
                s.logins.push(rec.params.clone());
                if (rec.param("account"), rec.param("passwd")) != (s.account.as_str(), s.password.as_str()) {
                    s.violations.push("login with an unknown account or password".into());
                }
                if let Some(code) = s.faults.login_error {
                    return envelope_err(code);
                }
                s.next_session += 1;
                let (sid, token) = (format!("mock-sid-{}", s.next_session), format!("mock-token-{}", s.next_session));
                s.sessions.insert(sid.clone(), token.clone());
                let mut data: Value = serde_json::from_str(state::LOGIN_TEMPLATE).unwrap();
                data["sid"] = json!(sid);
                data["synotoken"] = json!(token);
                data["did"] = json!(s.did);
                envelope_ok(data)
            }
            "logout" => {
                s.sessions.remove(rec.param("_sid"));
                envelope_ok(Value::Null)
            }
            other => {
                s.violations.push(format!("unknown auth method {other}"));
                envelope_err(102)
            }
        }
    }

    /// Measured 2026-11-13: only `quota` v2 as a `GET` without a body is answered; a `POST` with an
    /// empty form body is 101, version 1 and other method names are 103.
    fn info(&self, rec: &Recorded) -> Response<Body> {
        let mut s = self.state();
        if rec.http_method != "GET" || !rec.body.is_empty() {
            s.violations.push(format!("Info {} as {} with body {:?}", rec.method, rec.http_method, rec.body));
            return envelope_err(101);
        }
        if rec.method != "quota" || rec.version != "2" {
            s.violations.push(format!("Info {} v{} is not supported", rec.method, rec.version));
            return envelope_err(103);
        }
        envelope_ok(s.quota.clone())
    }

    fn json_param(&self, rec: &Recorded, name: &str) -> Option<String> {
        let parsed = json_str(rec.param(name));
        if parsed.is_none() {
            self.state().violations.push(format!(
                "{} {}: {name} is not a JSON string: {:?}",
                rec.api,
                rec.method,
                rec.param(name)
            ));
        }
        parsed
    }

    fn files_get(&self, rec: &Recorded) -> Response<Body> {
        let Some(path) = self.json_param(rec, "path") else { return envelope_err(120) };
        let s = self.state();
        match s.tree.resolve(&path) {
            Some(id) => envelope_ok(s.tree.item_json(&id)),
            None => envelope_err(1003),
        }
    }

    fn files_list(&self, rec: &Recorded) -> Response<Body> {
        let Some(path) = self.json_param(rec, "path") else { return envelope_err(120) };
        let offset: usize = rec.param("offset").parse().unwrap_or(0);
        let limit: usize = rec.param("limit").parse().unwrap_or(usize::MAX);
        let s = self.state();
        let Some(folder) = s.tree.resolve(&path) else { return envelope_err(1003) };
        let children = s.tree.live_children(&folder);
        let items: Vec<Value> = children.iter().skip(offset).take(limit).map(|id| s.tree.item_json(id)).collect();
        envelope_ok(json!({"items": items, "total": children.len()}))
    }

    /// Paging with `offset`/`limit` is measured for `Files list` only; assumed to work the same here.
    fn team_folders(&self, rec: &Recorded) -> Response<Body> {
        let offset: usize = rec.param("offset").parse().unwrap_or(0);
        let limit: usize = rec.param("limit").parse().unwrap_or(usize::MAX);
        let s = self.state();
        let template: Value = serde_json::from_str(state::TEAM_FOLDER_TEMPLATE).unwrap();
        let items: Vec<Value> = s
            .tree
            .team_folders
            .iter()
            .skip(offset)
            .take(limit)
            .map(|id| {
                let mut item = template["items"][0].clone();
                item["file_id"] = json!(id);
                item["name"] = json!(s.tree.nodes[id].name);
                item
            })
            .collect();
        envelope_ok(json!({"items": items, "total": s.tree.team_folders.len()}))
    }

    fn files_create(&self, rec: &Recorded) -> Response<Body> {
        let (Some(path), Some(kind)) = (self.json_param(rec, "path"), self.json_param(rec, "type")) else {
            return envelope_err(120);
        };
        let mut s = self.state();
        let Some((parent, name)) = split_child(&s.tree, &path) else { return envelope_err(1003) };
        if !s.tree.allows(&parent, "can_write") {
            return envelope_err(WRITE_REFUSED);
        }
        let id = s.tree.insert(&parent, &name, kind == "folder", Vec::new(), 0);
        envelope_ok(s.tree.item_json(&id))
    }

    fn files_update(&self, rec: &Recorded) -> Response<Body> {
        let (Some(path), Some(name)) = (self.json_param(rec, "path"), self.json_param(rec, "name")) else {
            return envelope_err(120);
        };
        let mut s = self.state();
        let Some(id) = s.tree.resolve(&path) else { return envelope_err(1003) };
        if !s.tree.allows(&id, "can_rename") || UNCLASSIFIED_NAMES.contains(&name.as_str()) {
            return envelope_err(WRITE_REFUSED);
        }
        s.tree.nodes.get_mut(&id).unwrap().name = name;
        s.tree.nodes.get_mut(&id).unwrap().revisions += 1;
        s.tree.touch(&id);
        envelope_ok(s.tree.item_json(&id))
    }

    fn start_task(&self, rec: &Recorded) -> Response<Body> {
        let files: Vec<String> = serde_json::from_str(rec.param("files")).unwrap_or_default();
        let mut s = self.state();
        let Some(id) = files.first().and_then(|f| s.tree.resolve(f)) else { return envelope_err(1003) };
        s.next_task += 1;
        let task_id = format!("task-{}", s.next_task);
        let result = if matches!(s.next_task_plan, TaskPlan::Conflict) {
            state::task_result(state::TASK_MOVE_CONFLICT, &task_id, None, None)
        } else if rec.method == "move" {
            let to = json_str(rec.param("to_parent_folder")).and_then(|p| s.tree.resolve(&p));
            let action = json_str(rec.param("conflict_action")).unwrap_or_default();
            let Some(to) = to else { return envelope_err(1003) };
            match s.tree.move_item(&id, &to, &action) {
                Ok(new_id) => {
                    let n = &s.tree.nodes[&new_id];
                    let target = json!({"file_id": new_id, "file_size": n.content.len(), "file_type": if n.folder {"dir"} else {"file"},
                        "name": n.name, "parent_id": n.parent, "path": s.tree.view_path(&new_id), "permanent_link": "PermanentLinkRedacted0000000000"});
                    state::task_result(state::TASK_MOVE_FINISHED, &task_id, Some(vec![target]), None)
                }
                Err(error) => state::task_result(state::TASK_MOVE_CONFLICT, &task_id, None, Some(vec![error])),
            }
        } else {
            if rec.param("permanent") != "false" {
                s.violations.push(format!("delete with permanent={:?}", rec.param("permanent")));
            }
            s.tree.remove(&id);
            state::task_result(state::TASK_DELETE_FINISHED, &task_id, None, None)
        };
        let plan = s.next_task_plan.clone();
        s.tasks.insert(task_id.clone(), Task { plan, polls: 0, result, delivered: false });
        envelope_ok(json!({"async_task_id": task_id}))
    }

    fn tasks_get(&self, rec: &Recorded) -> Response<Body> {
        let Some(task_id) = self.json_param(rec, "task_id") else { return envelope_err(401) };
        let mut s = self.state();
        let Some(task) = s.tasks.get_mut(&task_id) else { return envelope_err(1000) };
        if task.delivered {
            return envelope_err(1000);
        }
        task.polls += 1;
        let finished = match task.plan {
            TaskPlan::Finish { in_progress } => task.polls > in_progress,
            TaskPlan::Conflict => true,
            TaskPlan::Never => false,
            TaskPlan::TakenByOther => {
                task.delivered = true;
                return envelope_err(1000);
            }
        };
        if !finished {
            let mut v: Value = serde_json::from_str(state::TASK_IN_PROGRESS).unwrap();
            v["task_id"] = json!(task_id);
            return envelope_ok(v);
        }
        task.delivered = true;
        envelope_ok(task.result.clone())
    }

    fn download(&self, rec: &Recorded) -> Result<Response<Body>, Dropped> {
        let files: Vec<String> = serde_json::from_str(rec.param("files")).unwrap_or_default();
        let (content, drop_after, ignore_range) = {
            let mut s = self.state();
            if let Some((status, times)) = &mut s.faults.download_status
                && *times > 0
            {
                *times -= 1;
                let page = Response::builder()
                    .status(*status)
                    .header("content-type", "text/html")
                    .body(full("<html>proxy error</html>"));
                return Ok(page.unwrap());
            }
            let Some(id) = files.first().and_then(|f| s.tree.resolve(f)) else { return Ok(envelope_err(1003)) };
            let content = s.tree.nodes[&id].content.clone();
            let drop_after = match &mut s.faults.download_drop {
                Some((after, times)) if *times > 0 => {
                    *times -= 1;
                    Some(*after)
                }
                _ => None,
            };
            (content, drop_after, s.faults.ignore_range)
        };
        let range_from = rec
            .header("range")
            .strip_prefix("bytes=")
            .and_then(|r| r.strip_suffix('-'))
            .and_then(|r| r.parse::<usize>().ok())
            .filter(|_| !ignore_range);
        let start = range_from.unwrap_or(0).min(content.len());
        let total = content.len();
        let body_bytes = Bytes::from(content).slice(start..);
        let length = body_bytes.len();
        let chunks: Vec<Result<Frame<Bytes>, std::io::Error>> = {
            let mut out = Vec::new();
            let mut sent = 0;
            for piece in body_bytes.chunks(64 * 1024) {
                if let Some(limit) = drop_after
                    && sent + piece.len() > limit
                {
                    out.push(Ok(Frame::data(body_bytes.slice(sent..limit))));
                    out.push(Err(std::io::Error::other("mock dropped the download")));
                    break;
                }
                out.push(Ok(Frame::data(Bytes::copy_from_slice(piece))));
                sent += piece.len();
            }
            out
        };
        let mut response = Response::builder()
            .header("content-type", "application/octet-stream")
            .header("content-length", length.to_string())
            .header("accept-ranges", "bytes")
            .header("etag", "\"mock\"");
        response = match range_from {
            Some(from) => response
                .status(StatusCode::PARTIAL_CONTENT)
                .header("content-range", format!("bytes {from}-{}/{total}", total.saturating_sub(1))),
            None => response.status(StatusCode::OK),
        };
        let flushed_before_break =
            futures_util::StreamExt::then(futures_util::stream::iter(chunks), |frame| async move {
                if frame.is_err() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                frame
            });
        Ok(response.body(StreamBody::new(flushed_before_break).boxed()).unwrap())
    }

    /// `upload` v2 + `SLICEUPLOAD` (large-upload.md §1, §3.3, §3.4).
    async fn upload(&self, mut rec: Recorded, mut body: Incoming) -> Result<Response<Body>, Dropped> {
        rec.api = rec.param("api").to_owned();
        rec.method = rec.param("method").to_owned();
        rec.version = rec.param("version").to_owned();
        let index = {
            let mut s = self.state();
            s.requests.push(rec.clone());
            s.requests.len() - 1
        };
        if let Some(fault) = self.take_fault(&rec) {
            return fault;
        }
        let refused = {
            let mut s = self.state();
            s.upload_requests += 1;
            if s.faults.expire_sessions_at_upload == Some(s.upload_requests) {
                s.sessions.clear();
            }
            s.faults.refuse_uploads_from.is_some_and(|from| s.upload_requests >= from)
        };
        let boundary = multipart::boundary(rec.header("content-type")).unwrap_or_default();
        if let Some(code) = self.session_error(&rec).or(refused.then_some(WRITE_REFUSED)) {
            self.reject_after_reading(index, body, &boundary).await?;
            return Ok(envelope_err(code));
        }
        let tmp_id = rec.header("x-tmp-file").to_owned();
        if rec.header("x-type-name") != "SLICEUPLOAD" || tmp_id.is_empty() || rec.version != "2" {
            self.state().violations.push(format!("upload without SLICEUPLOAD v2 headers: {rec:?}"));
            return Ok(envelope_err(101));
        }
        let admitted = {
            let now = self.now();
            let mut s = self.state();
            let newly_created = !s.tmp.contains_key(&tmp_id);
            let tmp = s.tmp.entry(tmp_id.clone()).or_default();
            let busy = tmp.in_flight || tmp.locked_until.is_some_and(|until| now < until);
            if !busy {
                tmp.locked_until = None;
                tmp.in_flight = true;
            }
            (!busy).then_some(newly_created)
        };
        let Some(newly_created) = admitted else {
            self.reject_after_reading(index, body, &boundary).await?;
            return Ok(envelope_err(1054));
        };
        let throttle = self.state().faults.throttle_upload_bytes_per_sec;
        let mut buf = Vec::new();
        let mut data_index = None;
        loop {
            match body.frame().await {
                None => break,
                Some(Err(_)) => {
                    let received = multipart::file_content(&buf, &boundary, false).to_vec();
                    return Err(self.interrupted(index, &tmp_id, &received, DEFAULT_LOCK));
                }
                Some(Ok(frame)) => {
                    let Ok(data) = frame.into_data() else { continue };
                    if let Some(bps) = throttle {
                        tokio::time::sleep(Duration::from_secs_f64(data.len() as f64 / bps as f64)).await;
                    }
                    buf.extend_from_slice(&data);
                    let received = multipart::file_content(&buf, &boundary, true);
                    if !received.is_empty() && data_index.is_none() {
                        let mut s = self.state();
                        s.data_requests += 1;
                        data_index = Some(s.data_requests);
                    }
                    let planned =
                        self.state().faults.upload_drop.clone().filter(|d| Some(d.data_request) == data_index);
                    if let Some(drop) = planned.filter(|d| received.len() >= d.after_bytes) {
                        let kept = received[..drop.after_bytes].to_vec();
                        return Err(self.interrupted(index, &tmp_id, &kept, drop.lock));
                    }
                }
            }
        }
        let Some(parsed) = multipart::parse(&buf, &boundary) else {
            self.state().violations.push("unparsable multipart body".into());
            return Ok(envelope_err(101));
        };
        self.finish_upload(index, &tmp_id, newly_created, rec, parsed)
    }

    /// Reads the whole body of a rejected upload request (nothing is appended) so that the client
    /// gets the answer instead of a reset, and records how many file bytes it carried.
    async fn reject_after_reading(&self, index: usize, body: Incoming, boundary: &str) -> Result<(), Dropped> {
        let body = body.collect().await.map_err(|_| Dropped)?.to_bytes();
        self.state().requests[index].file_len = Some(multipart::file_content(&body, boundary, false).len());
        Ok(())
    }

    /// A broken request keeps every received byte and locks the temporary file (large-upload.md §3.4).
    fn interrupted(&self, index: usize, tmp_id: &str, received: &[u8], lock: Duration) -> Dropped {
        let now = self.now();
        let mut s = self.state();
        s.requests[index].file_len = Some(received.len());
        let tmp = s.tmp.entry(tmp_id.to_owned()).or_default();
        tmp.data.extend_from_slice(received);
        tmp.in_flight = false;
        tmp.locked_until = Some(now + lock);
        Dropped
    }

    fn finish_upload(
        &self,
        index: usize,
        tmp_id: &str,
        newly_created: bool,
        rec: Recorded,
        parsed: multipart::Parsed,
    ) -> Result<Response<Body>, Dropped> {
        let mut s = self.state();
        s.requests[index].file_len = Some(parsed.file.len());
        s.requests[index].params.extend(parsed.fields.clone());
        for (name, value) in &parsed.fields {
            if value.starts_with('"') {
                s.violations.push(format!("multipart field {name} has JSON quotes: {value}"));
                s.tmp.get_mut(tmp_id).unwrap().in_flight = false;
                return Ok(envelope_err(120));
            }
        }
        if parsed.fields.get("type").map(String::as_str) != Some("file")
            || parsed.fields.get("conflict_action").map(String::as_str) != Some("version")
        {
            s.violations.push(format!("upload fields: {:?}", parsed.fields));
        }
        let size = {
            let tmp = s.tmp.get_mut(tmp_id).unwrap();
            tmp.in_flight = false;
            tmp.data.extend_from_slice(&parsed.file);
            tmp.data.len()
        };
        if !parsed.file.is_empty()
            && let Some(d) = s.faults.clock_per_chunk
        {
            self.clock.advance(d);
        }
        if rec.header("x-file-chunk-end") != "true" {
            return Ok(envelope_ok(json!({"tmp_newly_created": newly_created, "uploaded_size": size})));
        }
        let path = parsed.fields.get("path").cloned().unwrap_or_default();
        let target = split_child(&s.tree, &path);
        if target.as_ref().is_some_and(|(parent, _)| !s.tree.allows(parent, "can_write")) {
            return Ok(envelope_err(WRITE_REFUSED));
        }
        let content = s.tmp.remove(tmp_id).unwrap().data;
        let modified_time: i64 = rec.param("modified_time").parse().unwrap_or(0);
        let Some((parent, name)) = target else { return Ok(envelope_err(1003)) };
        let id = match s.tree.child(&parent, &name) {
            Some(existing) => {
                let n = s.tree.nodes.get_mut(&existing).unwrap();
                n.content = content;
                n.modified_time = modified_time;
                n.revisions += 1;
                s.tree.touch(&existing);
                existing
            }
            None => s.tree.insert(&parent, &name, false, content, modified_time),
        };
        let mut item = s.tree.item_json(&id);
        item["uploaded_size"] = json!(size);
        if s.faults.lose_final_response {
            s.faults.lose_final_response = false;
            return Err(Dropped);
        }
        Ok(envelope_ok(item))
    }
}

fn split_child(tree: &Tree, path: &str) -> Option<(String, String)> {
    let (parent, name) = path.rsplit_once('/')?;
    let parent =
        if parent.starts_with("id:") || parent.starts_with('/') { tree.resolve(parent)? } else { return None };
    Some((parent, name.to_owned()))
}
