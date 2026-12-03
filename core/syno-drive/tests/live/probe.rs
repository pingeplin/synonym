//! Raw-layer probe (spec 2611.0004, "先驗證，後建構" step 2). Writes unredacted responses
//! (sid, synotoken and did removed) to `HM_PROBE_OUT` (default: the system temp directory), outside the repository.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use secrecy::SecretString;
use serde_json::{Value, json};
use syno_drive::Channels;
use syno_drive::raw::{self, ApiInfo, RawError, SliceRequest, Target, Tokens, json_string};

use crate::support::{LiveEnv, PinnedTransport, WriteGuard, test_folder_name, with_cleanup};

const FILES: &str = "SYNO.SynologyDrive.Files";
const TASKS: &str = "SYNO.SynologyDrive.Tasks";

pub(crate) struct Recorder {
    pub(crate) out: PathBuf,
    pub(crate) observations: Mutex<Vec<(String, Value)>>,
}

impl Recorder {
    pub(crate) fn discard() -> Recorder {
        let out = std::env::temp_dir().join("hm-live-discard");
        std::fs::create_dir_all(&out).unwrap();
        Recorder { out, observations: Mutex::new(Vec::new()) }
    }

    pub(crate) fn save(&self, name: &str, value: &Value) {
        std::fs::write(self.out.join(format!("{name}.json")), serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }

    pub(crate) fn observe(&self, name: &str, value: Value) {
        println!("OBSERVE {name}: {value}");
        self.observations.lock().unwrap().push((name.to_owned(), value));
    }

    pub(crate) fn flush(&self) {
        let all: serde_json::Map<String, Value> = self.observations.lock().unwrap().iter().cloned().collect();
        self.save("observations", &Value::Object(all));
    }
}

pub(crate) fn result_value(result: &Result<Value, RawError>) -> Value {
    match result {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": format!("{e:?}") }),
    }
}

pub(crate) struct Raw {
    pub(crate) ch: Channels,
    pub(crate) info: HashMap<String, ApiInfo>,
    pub(crate) tokens: Tokens,
    guard: Mutex<Option<WriteGuard>>,
}

const WRITE_METHODS: [&str; 4] = ["create", "update", "move", "delete"];

fn decoded_targets(params: &[(&str, String)]) -> Vec<String> {
    params
        .iter()
        .flat_map(|(name, value)| match *name {
            "path" | "to_parent_folder" => serde_json::from_str::<String>(value).into_iter().collect::<Vec<_>>(),
            "files" => serde_json::from_str::<Vec<String>>(value).unwrap_or_default(),
            _ => Vec::new(),
        })
        .collect()
}

impl Raw {
    /// About 1% of logins return a session that is invalid from its first request
    /// (live-probe §7.4). Like `DriveClient`'s re-login, this checks the new session and logs in again.
    pub(crate) async fn login(
        env: &LiveEnv,
        ch: Channels,
        info: HashMap<String, ApiInfo>,
    ) -> Result<(Raw, Vec<String>), RawError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (session, keys) = Self::login_once(env, ch.clone(), info.clone()).await?;
            match session.get("/mydrive").await {
                Err(RawError::Api { code: 1002 }) if attempt < 3 => {
                    println!("live: a new session was invalid from its first request; logging in again");
                    let _ = session.logout().await;
                }
                _ => return Ok((session, keys)),
            }
        }
    }

    pub(crate) async fn login_once(
        env: &LiveEnv,
        ch: Channels,
        info: HashMap<String, ApiInfo>,
    ) -> Result<(Raw, Vec<String>), RawError> {
        let path = info["SYNO.API.Auth"].path.clone();
        let data = raw::post_form(
            &ch.control,
            &ch.base_url,
            &path,
            &[
                ("api", "SYNO.API.Auth"),
                ("version", "6"),
                ("method", "login"),
                ("account", env.account.as_str()),
                ("passwd", env.password.as_str()),
                ("session", "SynologyDrive"),
                ("format", "sid"),
                ("enable_syno_token", "yes"),
            ],
        )
        .await?;
        let keys = data
            .as_object()
            .map(|o| o.iter().map(|(k, v)| format!("{k}: {}", json_type(v))).collect())
            .unwrap_or_default();
        let field = |k: &str| SecretString::from(data.get(k).and_then(Value::as_str).unwrap_or_default().to_owned());
        let tokens = Tokens { sid: field("sid"), synotoken: field("synotoken") };
        Ok((Raw { ch, info, tokens, guard: Mutex::new(None) }, keys))
    }

    /// Allows writes only inside the guard's test folder from now on.
    pub(crate) fn confine(&self, guard: WriteGuard) {
        *self.guard.lock().unwrap() = Some(guard);
    }

    pub(crate) fn guard(&self) -> WriteGuard {
        self.guard.lock().unwrap().clone().expect("this raw session is not confined to a test folder")
    }

    fn check_write(&self, targets: &[String]) {
        let guard = self.guard();
        targets.iter().for_each(|t| guard.check(t));
    }

    fn adopt_created(&self, response: &Result<Value, RawError>) {
        if let Ok(Some(id)) = response.as_ref().map(|v| v.get("file_id").and_then(Value::as_str)) {
            self.guard().adopt(id);
        }
    }

    /// Creates a fresh `/mydrive/hm-test-<16 hex>` and confines this session to it.
    pub(crate) async fn create_test_folder(&self) -> (String, String) {
        let path = format!("/mydrive/{}", test_folder_name());
        let params = [("path", json_string(&path)), ("type", json_string("folder"))];
        let created = raw::call(self.target(&self.ch.control, FILES), FILES, "create", 2, &params).await;
        let id = s(created.as_ref().expect("create test folder"), "file_id");
        self.confine(WriteGuard::new(path.clone(), [id.clone()]));
        (path, id)
    }

    pub(crate) fn target<'a>(&'a self, client: &'a reqwest::Client, api: &str) -> Target<'a> {
        Target { client, base_url: &self.ch.base_url, path: &self.info[api].path, tokens: &self.tokens }
    }

    pub(crate) async fn call(
        &self,
        api: &str,
        method: &str,
        version: u32,
        params: &[(&str, String)],
    ) -> Result<Value, RawError> {
        let write = api == FILES && WRITE_METHODS.contains(&method);
        if write {
            self.check_write(&decoded_targets(params));
        }
        let response = raw::call(self.target(&self.ch.control, api), api, method, version, params).await;
        if write {
            self.adopt_created(&response);
        }
        response
    }

    pub(crate) async fn logout(&self) -> Result<Value, RawError> {
        self.call("SYNO.API.Auth", "logout", 6, &[("session", "SynologyDrive".into())]).await
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Value, RawError> {
        self.call(FILES, "get", 3, &[("path", json_string(path))]).await
    }

    pub(crate) async fn list(&self, path: &str, offset: u64, limit: u64) -> Result<Value, RawError> {
        self.call(
            FILES,
            "list",
            2,
            &[("path", json_string(path)), ("offset", offset.to_string()), ("limit", limit.to_string())],
        )
        .await
    }

    pub(crate) async fn slice(
        &self,
        target: &str,
        tmp_id: &str,
        mtime: i64,
        end: bool,
        body: Vec<u8>,
    ) -> Result<Value, RawError> {
        let length = body.len() as u64;
        self.slice_body(target, tmp_id, mtime, end, reqwest::Body::from(body), length).await
    }

    pub(crate) async fn slice_body(
        &self,
        target: &str,
        tmp_id: &str,
        mtime: i64,
        end: bool,
        body: reqwest::Body,
        length: u64,
    ) -> Result<Value, RawError> {
        self.check_write(&[target.to_owned()]);
        let request = SliceRequest { target_path: target, tmp_id, modified_time: mtime, chunk_end: end };
        let response = raw::slice_upload(self.target(&self.ch.transfer, FILES), 2, &request, body, length).await;
        self.adopt_created(&response);
        response
    }

    pub(crate) async fn upload_whole(&self, target: &str, mtime: i64, body: Vec<u8>) -> (Value, Value) {
        let tmp_id = new_tmp_id();
        let query = self.slice(target, &tmp_id, mtime, false, Vec::new()).await.expect("upload query");
        let done = self.slice(target, &tmp_id, mtime, true, body).await.expect("upload data");
        (query, done)
    }

    pub(crate) async fn wait_task(&self, task_id: &str, rec: &Recorder, label: &str) -> Value {
        let mut saved_progress = false;
        for _ in 0..600 {
            let r = self.call(TASKS, "get", 1, &[("task_id", json_string(task_id))]).await;
            match &r {
                Ok(data) if data.get("status").and_then(Value::as_str) == Some("finished") => {
                    rec.save(&format!("tasks_get_{label}_finished"), data);
                    let again = self.call(TASKS, "get", 1, &[("task_id", json_string(task_id))]).await;
                    rec.observe(&format!("{label}: Tasks get after finished"), result_value(&again));
                    return data.clone();
                }
                Ok(data) => {
                    if !saved_progress {
                        rec.save(&format!("tasks_get_{label}_in_progress"), data);
                        saved_progress = true;
                    }
                }
                Err(_) => {
                    rec.observe(&format!("{label}: Tasks get error"), result_value(&r));
                    return Value::Null;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("task {task_id} did not finish");
    }
}

pub(crate) fn probe_out() -> PathBuf {
    std::env::var("HM_PROBE_OUT").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("hm-probe"))
}

fn json_type(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("bool {b}"),
        Value::Number(_) => "number".into(),
        Value::String(s) => format!("string len {}", s.len()),
        Value::Array(_) => "array".into(),
        Value::Object(_) => "object".into(),
    }
}

pub(crate) fn new_tmp_id() -> String {
    let bytes: [u8; 16] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_else(|| panic!("no string {key} in {v}")).to_owned()
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

#[tokio::test]
#[ignore]
async fn probe_raw_layer() {
    let env = LiveEnv::from_env();
    let out = probe_out();
    std::fs::create_dir_all(&out).unwrap();
    let rec = std::sync::Arc::new(Recorder { out, observations: Mutex::new(Vec::new()) });

    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    let wanted = ["SYNO.API.Auth", FILES, "SYNO.SynologyDrive.TeamFolders", TASKS];
    let info_subset: serde_json::Map<String, Value> = wanted
        .iter()
        .map(|n| {
            (
                n.to_string(),
                json!({"path": info[*n].path, "minVersion": info[*n].min_version, "maxVersion": info[*n].max_version}),
            )
        })
        .collect();
    rec.save("api_info_subset", &Value::Object(info_subset));

    let (main, keys) = Raw::login(&env, ch.clone(), info.clone()).await.expect("POST login");
    rec.observe("login POST succeeded; response keys", json!(keys));
    let main = std::sync::Arc::new(main);

    let team = main
        .call("SYNO.SynologyDrive.TeamFolders", "list", 1, &[("offset", "0".into()), ("limit", "1000".into())])
        .await;
    rec.save("teamfolders_list", &result_value(&team));
    let mydrive = main.get("/mydrive").await;
    rec.save("files_get_mydrive", &result_value(&mydrive));

    let (folder_path, folder_id) = main.create_test_folder().await;
    rec.observe("test folder created", json!(folder_path));

    let body_main = main.clone();
    let body_rec = rec.clone();
    let body_folder = folder_path.clone();
    let body_folder_id = folder_id.clone();
    let body = async move { probe_body(&body_main, &body_rec, &body_folder, &body_folder_id).await };

    let cleanup_main = main.clone();
    let cleanup_rec = rec.clone();
    let cleanup = async move {
        let del = cleanup_main
            .call(
                FILES,
                "delete",
                2,
                &[("files", json!([format!("id:{folder_id}")]).to_string()), ("permanent", "false".into())],
            )
            .await;
        cleanup_rec.observe("cleanup delete", result_value(&del));
        if let Ok(d) = &del {
            cleanup_main.wait_task(&s(d, "async_task_id"), &cleanup_rec, "cleanup").await;
        }
        let root = cleanup_main.list("/mydrive", 0, 1000).await;
        let lo = cleanup_main.logout().await;
        cleanup_rec.observe("logout", result_value(&lo));
        cleanup_rec.flush();
        assert_folder_gone(&root, &folder_path);
    };
    with_cleanup(body, cleanup).await;
}

/// After cleanup, the test folder must not be listed in My Drive.
pub(crate) fn assert_folder_gone(root_listing: &Result<Value, RawError>, folder_path: &str) {
    let name = folder_path.trim_start_matches("/mydrive/");
    let listing = root_listing.as_ref().expect("list /mydrive after cleanup");
    let names: Vec<&str> =
        listing["items"].as_array().into_iter().flatten().filter_map(|i| i["name"].as_str()).collect();
    assert!(!names.contains(&name), "the test folder is still in My Drive after cleanup");
}

async fn probe_body(main: &Raw, rec: &Recorder, folder: &str, folder_id: &str) {
    let id_folder = format!("id:{folder_id}");

    // "Live id paths work like plain paths": id: paths, compared with ordinary paths.
    let mtime = 1_600_000_000;
    let content = pattern(1024 * 1024, 7);
    let (query, x) = main.upload_whole(&format!("{id_folder}/x.txt"), mtime, content.clone()).await;
    rec.save("upload_query_new_tmp", &query);
    rec.save("upload_final", &x);
    let x_id = s(&x, "file_id");

    let by_id = main.get(&format!("id:{x_id}")).await.expect("get id:");
    let by_path = main.get(&format!("{folder}/x.txt")).await.expect("get path");
    rec.save("files_get_file", &by_id);
    rec.observe("Live id paths work like plain paths: get id: == get path", json!(by_id == by_path));

    let list_id = main.list(&id_folder, 0, 1000).await.expect("list id:");
    let list_path = main.list(folder, 0, 1000).await.expect("list path");
    rec.observe("Live id paths work like plain paths: list id: == list path", json!(list_id == list_path));

    let sub = main
        .call(
            FILES,
            "create",
            2,
            &[("path", json_string(&format!("{id_folder}/sub"))), ("type", json_string("folder"))],
        )
        .await;
    rec.observe("Live id paths work like plain paths: create id:F/sub", result_value(&sub));
    let sub_id = s(sub.as_ref().expect("create id:F/sub"), "file_id");
    let sub2 = main
        .call(FILES, "create", 2, &[("path", json_string(&format!("{folder}/sub2"))), ("type", json_string("folder"))])
        .await;
    rec.observe("Live id paths work like plain paths: create path sub2 ok", json!(sub2.is_ok()));

    let renamed = main
        .call(FILES, "update", 2, &[("path", json_string(&format!("id:{x_id}"))), ("name", json_string("y.txt"))])
        .await;
    rec.save("files_update_rename", &result_value(&renamed));
    let renamed = renamed.expect("update id:");
    rec.observe(
        "Live id paths work like plain paths: update id: name",
        json!({"name": renamed.get("name"), "file_id_same": s(&renamed, "file_id") == x_id}),
    );
    let renamed_by_path = main.get(&format!("{folder}/y.txt")).await;
    rec.observe(
        "Live id paths work like plain paths: rename visible via path",
        json!(renamed_by_path.as_ref().map(|v| s(v, "file_id") == x_id).unwrap_or(false)),
    );

    let (_, x2) = main.upload_whole(&format!("{folder}/x2.txt"), mtime, pattern(1000, 3)).await;
    rec.observe("Live id paths work like plain paths: upload by path ok", json!(x2.get("file_id").is_some()));

    // Download, Range.
    let response =
        raw::download(main.target(&main.ch.transfer, FILES), &format!("id:{x_id}"), 2, None).await.expect("download");
    let status = response.status().as_u16();
    let headers: Vec<String> = response.headers().keys().map(|k| k.to_string()).collect();
    let downloaded = response.bytes().await.unwrap();
    rec.observe(
        "download",
        json!({"status": status, "equal": downloaded.as_ref() == content.as_slice(), "headers": headers}),
    );
    let half = (content.len() / 2) as u64;
    let response = raw::download(main.target(&main.ch.transfer, FILES), &format!("id:{x_id}"), 2, Some(half))
        .await
        .expect("range download");
    let status = response.status().as_u16();
    let content_range = response.headers().get("content-range").map(|v| v.to_str().unwrap().to_owned());
    let tail = response.bytes().await.unwrap();
    rec.observe(
        "range download",
        json!({"status": status, "content_range": content_range, "equal": tail.as_ref() == &content[half as usize..]}),
    );

    // Pagination and the `total` field.
    let page = main.list(&id_folder, 0, 2).await.expect("list page");
    rec.save("files_list_page", &page);
    let page2 = main.list(&id_folder, 2, 2).await.expect("list page 2");
    rec.observe("list paging", json!({"page1_len": page["items"].as_array().map(Vec::len), "page2_len": page2["items"].as_array().map(Vec::len), "total": page.get("total"), "keys": page.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>())}));
    let sorted = main
        .call(
            FILES,
            "list",
            2,
            &[
                ("path", json_string(&id_folder)),
                ("offset", "0".into()),
                ("limit", "1000".into()),
                ("sort_by", json_string("name")),
                ("sort_direction", json_string("asc")),
            ],
        )
        .await;
    rec.observe(
        "list with sort_by=name asc",
        json!(
            sorted
                .as_ref()
                .map(|v| v["items"].as_array().map(|a| a.iter().map(|i| i["name"].clone()).collect::<Vec<_>>()))
                .map_err(|e| format!("{e:?}"))
        ),
    );
    rec.save("files_list", &list_id);

    // "Live id paths work like plain paths" move and delete by id:.
    let moved = main
        .call(
            FILES,
            "move",
            2,
            &[
                ("files", json!([format!("id:{x_id}")]).to_string()),
                ("to_parent_folder", json_string(&format!("id:{sub_id}"))),
                ("conflict_action", json_string("stop")),
            ],
        )
        .await;
    rec.save("files_move", &result_value(&moved));
    let moved_task = main.wait_task(&s(moved.as_ref().expect("move"), "async_task_id"), rec, "move").await;
    let after_move = main.get(&format!("id:{x_id}")).await;
    rec.observe(
        "Live id paths work like plain paths: move id: then get",
        json!(
            after_move
                .as_ref()
                .map(|v| json!({"parent_is_sub": s(v, "parent_id") == sub_id, "file_id_same": s(v, "file_id") == x_id}))
                .map_err(|e| format!("{e:?}"))
        ),
    );
    rec.observe("move task result", moved_task);

    // Move with a name conflict to capture a failed task (live-probe §4: 1022).
    let (_, clash) = main.upload_whole(&format!("{folder}/y.txt"), mtime, pattern(10, 1)).await;
    let clash_move = main
        .call(
            FILES,
            "move",
            2,
            &[
                ("files", json!([format!("id:{}", s(&clash, "file_id"))]).to_string()),
                ("to_parent_folder", json_string(&format!("id:{sub_id}"))),
                ("conflict_action", json_string("stop")),
            ],
        )
        .await
        .expect("conflicting move");
    let failed = main.wait_task(&s(&clash_move, "async_task_id"), rec, "move_conflict").await;
    rec.observe("conflicting move result", failed);

    // "Live file id stays the same", "Live rename keeps the hash", "Live versioned upload adds a revision": file_id, hash, revisions across rename and a versioned re-upload.
    let (_, a) = main.upload_whole(&format!("{id_folder}/a.txt"), mtime, pattern(5000, 11)).await;
    let a_id = s(&a, "file_id");
    let a0 = main.get(&format!("id:{a_id}")).await.unwrap();
    let a1 = main
        .call(FILES, "update", 2, &[("path", json_string(&format!("id:{a_id}"))), ("name", json_string("b.txt"))])
        .await
        .unwrap();
    let a1 = main.get(&format!("id:{}", s(&a1, "file_id"))).await.unwrap();
    let (_, a2u) = main.upload_whole(&format!("{id_folder}/b.txt"), mtime + 5, pattern(6000, 12)).await;
    let a2 = main.get(&format!("id:{}", s(&a2u, "file_id"))).await.unwrap();
    rec.observe(
        "file id, hash and revisions",
        json!({
            "file_id_after_rename_same": s(&a1, "file_id") == a_id,
            "file_id_after_version_upload_same": s(&a2, "file_id") == a_id,
            "hash_after_rename_same": a0["hash"] == a1["hash"],
            "hash_after_new_content_changed": a1["hash"] != a2["hash"],
            "revisions": [a0["revisions"].clone(), a1["revisions"].clone(), a2["revisions"].clone()],
            "modified_time_after_upload": a2["modified_time"].clone(),
            "change_id": [a0["change_id"].clone(), a1["change_id"].clone(), a2["change_id"].clone()],
        }),
    );

    // Same tmp id queried again after completion (large-upload.md §3.3).
    let tmp_id = new_tmp_id();
    let target = format!("{id_folder}/q.txt");
    main.slice(&target, &tmp_id, mtime, false, Vec::new()).await.unwrap();
    let first = main.slice(&target, &tmp_id, mtime, false, pattern(4096, 5)).await.unwrap();
    rec.save("upload_chunk_response", &first);
    let mid = main.slice(&target, &tmp_id, mtime, false, Vec::new()).await.unwrap();
    rec.save("upload_query_existing_tmp", &mid);
    main.slice(&target, &tmp_id, mtime, true, pattern(4096, 6)).await.unwrap();
    let reused = main.slice(&target, &tmp_id, mtime, false, Vec::new()).await.unwrap();
    rec.observe("query after completion", reused);

    // "Live not-found error codes": NotFound.
    let del = main
        .call(
            FILES,
            "delete",
            2,
            &[("files", json!([format!("id:{a_id}")]).to_string()), ("permanent", "false".into())],
        )
        .await;
    rec.save("files_delete", &result_value(&del));
    main.wait_task(&s(del.as_ref().expect("delete id:"), "async_task_id"), rec, "delete").await;
    let gone = main.get(&format!("id:{a_id}")).await;
    rec.save("files_get_deleted", &result_value(&gone));
    let never = main.get(&format!("{id_folder}/no-such-file")).await;
    rec.observe("Live not-found error codes: get never-existed", result_value(&never));
    let listing = main.list(&id_folder, 0, 1000).await.unwrap();
    let still_listed = listing["items"].as_array().unwrap().iter().any(|i| i["file_id"] == a_id);
    rec.observe("A7 deleted item still in list", json!(still_listed));

    // "Live logged-out session error codes": a logged-out session.
    let (other, _) = Raw::login(&LiveEnv::from_env(), main.ch.clone(), main.info.clone()).await.expect("second login");
    other.logout().await.expect("logout second");
    let stale = other.list(&id_folder, 0, 10).await;
    rec.observe("Live logged-out session error codes: list with logged-out sid", result_value(&stale));

    // "Live two sessions work side by side": two sessions at once.
    let env = LiveEnv::from_env();
    let (a, _) = Raw::login(&env, main.ch.clone(), main.info.clone()).await.expect("session A");
    let (b, _) = Raw::login(&env, main.ch.clone(), main.info.clone()).await.expect("session B");
    let mut ok = 0;
    for _ in 0..5 {
        ok += a.list(&id_folder, 0, 10).await.is_ok() as u32;
        ok += b.list(&id_folder, 0, 10).await.is_ok() as u32;
    }
    a.logout().await.expect("logout A");
    let b_after = b.list(&id_folder, 0, 10).await.is_ok();
    b.logout().await.expect("logout B");
    rec.observe("Live two sessions work side by side", json!({"interleaved_ok": ok, "b_after_a_logout": b_after}));
}

async fn move_and_compare(
    main: &Raw,
    rec: &Recorder,
    label: &str,
    files_path: &str,
    old_id: &str,
    to: &str,
    conflict: &str,
) {
    let moved = main
        .call(
            FILES,
            "move",
            2,
            &[
                ("files", json!([files_path]).to_string()),
                ("to_parent_folder", json_string(to)),
                ("conflict_action", json_string(conflict)),
            ],
        )
        .await
        .expect("move");
    let task = main.wait_task(&s(&moved, "async_task_id"), rec, label).await;
    let target_id = task.pointer("/result/targets/0/file_id").cloned();
    let old = main.get(&format!("id:{old_id}")).await;
    rec.observe(
        label,
        json!({
            "target_file_id_same_as_before": target_id == Some(Value::String(old_id.to_owned())),
            "get_old_id": old.as_ref().map(|v| json!({"removed": v["removed"], "display_path_has_recycle": v["display_path"].as_str().unwrap_or("").contains("recycle")})).map_err(|e| format!("{e:?}")),
        }),
    );
}

async fn followup_body(main: &Raw, rec: &Recorder, folder: &str, folder_id: &str) {
    let id_folder = format!("id:{folder_id}");
    let mtime = 1_600_000_000;
    let create = |path: String| async move {
        s(
            &main
                .call(FILES, "create", 2, &[("path", json_string(&path)), ("type", json_string("folder"))])
                .await
                .expect("create"),
            "file_id",
        )
    };
    let up = |path: String| async move { s(&main.upload_whole(&path, mtime, pattern(2048, 9)).await.1, "file_id") };
    let d1 = create(format!("{id_folder}/d1")).await;
    let d2 = create(format!("{id_folder}/d2")).await;

    let f1 = up(format!("{folder}/d1/f1.txt")).await;
    move_and_compare(
        main,
        rec,
        "file move by path, stop",
        &format!("{folder}/d1/f1.txt"),
        &f1,
        &format!("id:{d2}"),
        "stop",
    )
    .await;
    let f2 = up(format!("{folder}/d1/f2.txt")).await;
    move_and_compare(
        main,
        rec,
        "file move by id, autorename",
        &format!("id:{f2}"),
        &f2,
        &format!("id:{d2}"),
        "autorename",
    )
    .await;
    let f3 = up(format!("{folder}/d1/f3.txt")).await;
    move_and_compare(main, rec, "file move by id, to path", &format!("id:{f3}"), &f3, &format!("{folder}/d2"), "stop")
        .await;

    let g = create(format!("id:{d1}/g")).await;
    let child = up(format!("id:{g}/c.txt")).await;
    move_and_compare(main, rec, "folder move by id, stop", &format!("id:{g}"), &g, &format!("id:{d2}"), "stop").await;
    let child_after = main.get(&format!("id:{child}")).await;
    rec.observe("child of moved folder: get old id", result_value(&child_after.map(|v| json!({"removed": v["removed"], "path_has_d2": v["display_path"].as_str().unwrap_or("").contains("/d2/")}))));

    let f4 = up(format!("{folder}/d1/f4.txt")).await;
    let renamed = main
        .call(FILES, "update", 2, &[("path", json_string(&format!("id:{f4}"))), ("name", json_string("f4b.txt"))])
        .await
        .unwrap();
    rec.observe("file rename in place keeps file_id", json!(s(&renamed, "file_id") == f4));

    let f5 = up(format!("{folder}/d1/f5.txt")).await;
    let del = main
        .call(FILES, "delete", 2, &[("files", json!([format!("id:{f5}")]).to_string()), ("permanent", "false".into())])
        .await
        .unwrap();
    main.wait_task(&s(&del, "async_task_id"), rec, "delete_f5").await;
    let by_id = main.get(&format!("id:{f5}")).await;
    rec.observe("get trashed file by id", result_value(&by_id.map(|v| json!({"file_id_same": s(&v, "file_id") == f5, "removed": v["removed"], "parent_is_d1": s(&v, "parent_id") == d1}))));
    let by_path = main.get(&format!("{folder}/d1/f5.txt")).await;
    rec.observe("get trashed file by original path", result_value(&by_path.map(|v| v["removed"].clone())));
    let by_id_child = main.get(&format!("id:{d1}/f5.txt")).await;
    rec.observe("get trashed file by id:parent/name", result_value(&by_id_child.map(|v| v["removed"].clone())));

    let env = LiveEnv::from_env();
    let (stale, _) = Raw::login(&env, main.ch.clone(), main.info.clone()).await.expect("login");
    stale.logout().await.expect("logout");
    rec.observe("stale sid: Files get", result_value(&stale.get(&id_folder).await));
    rec.observe("stale sid: Files list", result_value(&stale.list(&id_folder, 0, 1).await));
    rec.observe(
        "stale sid: TeamFolders list",
        result_value(
            &stale
                .call("SYNO.SynologyDrive.TeamFolders", "list", 1, &[("offset", "0".into()), ("limit", "1".into())])
                .await,
        ),
    );
    rec.observe(
        "stale sid: Tasks get",
        result_value(&stale.call(TASKS, "get", 1, &[("task_id", json_string("task-999999"))]).await),
    );
    rec.observe("stale sid: Auth logout", result_value(&stale.logout().await));
    let garbage = Raw {
        ch: main.ch.clone(),
        info: main.info.clone(),
        tokens: Tokens {
            sid: SecretString::from("not-a-session".to_owned()),
            synotoken: SecretString::from("not-a-token".to_owned()),
        },
        guard: Mutex::new(None),
    };
    rec.observe("garbage sid: Files list", result_value(&garbage.list(&id_folder, 0, 1).await));
    let (live, _) = Raw::login(&env, main.ch.clone(), main.info.clone()).await.expect("login");
    let wrong_token = Raw {
        ch: main.ch.clone(),
        info: main.info.clone(),
        tokens: Tokens { sid: live.tokens.sid.clone(), synotoken: SecretString::from("not-a-token".to_owned()) },
        guard: Mutex::new(None),
    };
    rec.observe("valid sid, wrong synotoken: Files list", result_value(&wrong_token.list(&id_folder, 0, 1).await));
    live.logout().await.expect("logout");
}

async fn move_conflict_body(main: &Raw, rec: &Recorder, folder: &str, folder_id: &str) {
    let id_folder = format!("id:{folder_id}");
    let mtime = 1_600_000_000;
    let create = |path: String| async move {
        s(
            &main
                .call(FILES, "create", 2, &[("path", json_string(&path)), ("type", json_string("folder"))])
                .await
                .expect("create"),
            "file_id",
        )
    };
    let up = |path: String| async move { s(&main.upload_whole(&path, mtime, pattern(2048, 9)).await.1, "file_id") };
    let d1 = create(format!("{id_folder}/d1")).await;
    let d2 = create(format!("{id_folder}/d2")).await;

    let f1 = up(format!("{folder}/d1/f1.txt")).await;
    move_and_compare(
        main,
        rec,
        "file by path, autorename",
        &format!("{folder}/d1/f1.txt"),
        &f1,
        &format!("id:{d2}"),
        "autorename",
    )
    .await;
    let g = create(format!("id:{d1}/g")).await;
    let child = up(format!("id:{g}/c.txt")).await;
    move_and_compare(main, rec, "folder by id, autorename", &format!("id:{g}"), &g, &format!("id:{d2}"), "autorename")
        .await;
    rec.observe(
        "child of folder moved with autorename keeps id",
        json!(main.get(&format!("id:{child}")).await.is_ok()),
    );
    let f2 = up(format!("{folder}/d1/f2.txt")).await;
    move_and_compare(main, rec, "file by id, stop (repeat)", &format!("id:{f2}"), &f2, &format!("id:{d2}"), "stop")
        .await;
    let f3 = up(format!("{folder}/d1/same.txt")).await;
    up(format!("{folder}/d2/same.txt")).await;
    let moved = main
        .call(
            FILES,
            "move",
            2,
            &[
                ("files", json!([format!("id:{f3}")]).to_string()),
                ("to_parent_folder", json_string(&format!("id:{d2}"))),
                ("conflict_action", json_string("autorename")),
            ],
        )
        .await
        .expect("move");
    let task = main.wait_task(&s(&moved, "async_task_id"), rec, "autorename_clash").await;
    rec.observe("autorename with a name clash", json!({"target": task.pointer("/result/targets/0").map(|t| json!({"same_id": t["file_id"] == f3, "name": t["name"]})), "errors": task.pointer("/result/errors")}));
    let f4 = up(format!("{folder}/d1/f4.txt")).await;
    let moved = main
        .call(
            FILES,
            "move",
            2,
            &[
                ("files", json!([format!("id:{f4}")]).to_string()),
                ("to_parent_folder", json_string(&format!("id:{d2}"))),
            ],
        )
        .await;
    match moved {
        Ok(m) => {
            let task = main.wait_task(&s(&m, "async_task_id"), rec, "no_conflict_action").await;
            rec.observe("move without conflict_action", json!({"same_id": task.pointer("/result/targets/0/file_id") == Some(&Value::String(f4.clone())), "errors": task.pointer("/result/errors")}));
        }
        Err(e) => rec.observe("move without conflict_action", json!(format!("{e:?}"))),
    }
}

/// Logs in, creates a confined test folder, runs `body`, then deletes the folder, logs out and
/// asserts that the folder is gone (also when `body` panics).
async fn in_test_folder<F, Fut>(body: F)
where
    F: FnOnce(std::sync::Arc<Raw>, std::sync::Arc<Recorder>, String, String) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let env = LiveEnv::from_env();
    let out = probe_out();
    std::fs::create_dir_all(&out).unwrap();
    let rec = std::sync::Arc::new(Recorder { out, observations: Mutex::new(Vec::new()) });
    let transport = PinnedTransport::new(&env);
    let ch = transport.channels().clone();
    let info = raw::api_info(&ch.control, &ch.base_url).await.expect("SYNO.API.Info");
    let (main, _) = Raw::login(&env, ch, info).await.expect("login");
    let main = std::sync::Arc::new(main);
    let (folder_path, folder_id) = main.create_test_folder().await;

    let work = body(main.clone(), rec.clone(), folder_path.clone(), folder_id.clone());
    let cleanup = async move {
        let files = json!([format!("id:{folder_id}")]).to_string();
        let del = main.call(FILES, "delete", 2, &[("files", files), ("permanent", "false".into())]).await;
        if let Ok(d) = &del {
            main.wait_task(&s(d, "async_task_id"), &rec, "cleanup").await;
        }
        let root = main.list("/mydrive", 0, 1000).await;
        rec.observe("logout", result_value(&main.logout().await));
        rec.flush();
        assert_folder_gone(&root, &folder_path);
    };
    with_cleanup(work, cleanup).await;
}

#[tokio::test]
#[ignore]
async fn probe_move_conflict() {
    in_test_folder(|main, rec, path, id| async move { move_conflict_body(&main, &rec, &path, &id).await }).await;
}

#[tokio::test]
#[ignore]
async fn probe_followup() {
    in_test_folder(|main, rec, path, id| async move { followup_body(&main, &rec, &path, &id).await }).await;
}
