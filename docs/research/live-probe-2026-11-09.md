# 開發用 NAS 實測紀錄（2026-11-09）

環境：DSM 7.x，Synology Drive Server 4.0，`SYNO.SynologyDrive.Files` 支援 v1–v11。使用一個沒有開啟 2FA 的測試帳號。所有寫入操作都只在 `/mydrive/` 下的暫時資料夾進行，測試後已經刪除。

## 1. `change_id` 和 `max_id`

建立 `/mydrive/hm-probe-test/a/b/f.txt`，然後依序操作。每一列是該操作完成後，各路徑的 `change_id`（括號內是 `max_id`）。

| 操作 | `/mydrive` | `hm-probe-test` | `a` | `a/b` | `c` |
|---|---|---|---|---|---|
| 建立 `a/b/f.txt` | 9 (9) | 9 (9) | 9 (9) | 9 (9) | — |
| 修改 `f.txt` | 10 (10) | 10 (10) | 10 (10) | 10 (10) | — |
| 建立兄弟資料夾 `c` | — | — | 10 | — | 12 (12) |
| 刪除 `f.txt` | **13 (12)** | **13 (12)** | **13 (10)** | **13 (10)** | 12 (12) |
| 上傳 `c/g.txt` | 14 (14) | 14 (14) | **13** | — | 14 (14) |
| 改名 `g.txt` → `h.txt` | 15 (15) | 15 (15) | **13** | — | 15 (15) |
| 移動 `c/h.txt` → `a/b/` | 16 | 16 | 16 | 16 | 16 |

結論：

- 在任何子項目上新增、修改、刪除、改名、移動，都會讓這條路徑上**每一層**的 `change_id` 增加，一路到根目錄。
- 移動時，來源和目的地兩邊的 `change_id` 都會增加。
- 沒有改變的兄弟子樹，`change_id` 保持不變（`a` 在 `c` 改變時保持 13）。
- **刪除時 `max_id` 不會增加**，所以不能用 `max_id` 當錨點。
- `Files list` v2 會回傳每個子項目的 `change_id`。
- 每個 view 有自己的計數器：My Drive 是 16，團隊資料夾 `video` 的根目錄是 174。

## 2. 項目識別碼

- 一個資料夾經過「移動 + 自動改名」後，`file_id` 保持不變（`x` → `dst/x (1)`）。
- 每次修改內容，`hash` 和 `version_id` 都會改變。`hash` 只由檔案內容決定，但**不是**內容的 MD5（[large-upload.md](large-upload.md)）。

## 3. 下載

`Files download` v2 加上 `Range: bytes=0-0`，回傳 `HTTP/2 206`、`content-range: bytes 0-0/2`、`content-length: 1`，以及 `etag`。

## 4. 非同步工作（刪除、移動）

- 刪除和移動回傳 `{"async_task_id":"task-N"}`。
- 查詢：`SYNO.SynologyDrive.Tasks` v1 `get`，參數 `task_id="task-N"`。用 `id` 當參數會得到錯誤 401。
- 回應：`status`（`in_progress` 或 `finished`）、`progress`、`result.errors`、`result.targets`（移動後的 `file_id`、`parent_id`、`path`）。
- **失敗不會顯示在呼叫本身。** 用 `conflict_action="stop"` 移動到已經有同名項目的地方：`move` 回傳 `success: true`，工作完成後才在 `result.errors` 裡出現 `{"code":1022,"message":"file operation is stopped"}`。
- **已經完成的工作只能讀一次。** `get` 和 `list` 都會把已完成的工作取走，第二次讀取得到錯誤 1000。
- **工作以帳號為單位，不是以 session 為單位。** 第二次登入後，`list` 回傳了第一次 session 的 task-1 到 task-3，而且編號繼續累加。

對設計的影響：同一個帳號的其他 client（例如 Drive 網頁介面會呼叫 `list`）可能先把結果取走。工作結果只能用來顯示錯誤，正確性必須靠 `change_id` 重新列出來確認。

## 5. REST API

`POST /api/SynologyDrive/default/v1/login` 和 `.../v2/login` 用空的 JSON body，都回傳 `{"error":{"code":400},"success":false}`。所以這兩個端點存在。其他 REST 端點沒有測試。

## 6. DSM 連線

- DSM 使用自訂 HTTPS port（不是 5001）。port 80 和 443 只回傳一個轉向頁面。
- 直接用 LAN IP 連線時，憑證是自簽的。實測時用了 `curl -k`，產品裡**不可以**這樣做（請看 [quickconnect.md](quickconnect.md) §5）。
- 補充（2611.0004 probe）：LAN IP 的憑證是 `CN=synology`，由 `CN=Synology Inc. CA` 簽發（不是 leaf 自簽）。Live 測試用 leaf 憑證的 SHA-256 釘選，不驗證憑證鏈和主機名稱。

## 7. syno-drive 實作前的 probe（spec 2611.0004）

日期：2026-11-09。用 `core/syno-drive` 的原始請求層（`raw.rs`）和 `tests/live/probe.rs` 執行 3 次（`probe_raw_layer`、`probe_followup`、`probe_move_conflict`）。測試帳號，沒有 2FA。所有寫入都在新建的 `/mydrive/hm-test-<16 hex>/`，結束時刪除（`permanent=false`），之後 `list /mydrive` 確認資料夾已經不在。所有 session 都已經登出。

### 7.1 請求格式

| 項目 | 結果 |
|---|---|
| 登入用 `POST`，所有參數（包括密碼）放在 form body | ✅ 成功 |
| 登入回應的欄位 | `did`、`is_portal_port`、`sid`、`synotoken`。**沒有開啟 2FA 也回傳 `did`。** |
| 控制請求：`api`、`method`、`version`、`_sid` 放在 query string，其他參數放在 `POST` form body，header `X-SYNO-TOKEN` | ✅ 成功 |
| `SYNO.API.Info`：`SYNO.API.Auth` v1–7、`Files` v1–11、`TeamFolders` v1–1、`Tasks` v1–1，`path` 都是 `entry.cgi` | ✅ |
| `Files list` 回應 | `{"items": [...], "total": N}`。`offset`/`limit` 分頁正確（4 個項目，`limit=2`：2 + 2）。 |
| `Files list` 的 `sort_by="name"`、`sort_direction="asc"` | ✅ 接受，依名稱排序 |
| `Files list` 的項目欄位 | 和 `get` v3 相同，只少 `node_locking` |
| `Files get /mydrive` | `file_id` = My Drive 根目錄，`parent_id: "0"`，`name: ""`，`display_path: "/mydrive"` |
| `TeamFolders list` 回應 | `{"items": [{file_id, name, team_id, capabilities, enable_versioning, keep_versions, disable_download}], "total": N}`。`capabilities` 有 11 個欄位（沒有 `can_auto_lock`、`can_lock`）。 |
| `type` 的值 | 資料夾是 `"dir"`，檔案是 `"file"` |
| `capabilities` 的值（`Files`） | 13 個 boolean：`can_auto_lock`、`can_comment`、`can_delete`、`can_download`、`can_encrypt`、`can_lock`、`can_organize`、`can_preview`、`can_read`、`can_rename`、`can_share`、`can_sync`、`can_write` |
| 下載（不帶 Range） | `200`，有 `etag`、`accept-ranges`、`content-length`、`last-modified` |
| 下載帶 `Range: bytes=524288-`（1 MiB 檔案） | `206`，`content-range: bytes 524288-1048575/1048576`，內容正確 |
| `move`、`delete` 回應 | `{"async_task_id": "task-N"}` |
| `Tasks get`（`in_progress`） | `{progress, result: {action, errors, names, params}, status, task_id}`；`errors` 可能是 `null` |
| `Tasks get`（`move` 成功，`finished`） | `result.errors: []`，`result.targets: [{file_id, file_size, file_type, name, parent_id, path, permanent_link}]` |
| `Tasks get`（`delete` 成功，`finished`） | `result.errors: null`，**沒有** `targets` |
| `Tasks get`（`move` 失敗，`finished`） | `result.errors: [{code: 1022, context: {file_type, name, path}, message}]`，沒有 `targets` |
| 完成後再 `Tasks get` | 錯誤 1000（和 §4 相同） |
| 上傳查詢（新 `tmp_id`） | `{tmp_newly_created: true, uploaded_size: 0}` |
| 上傳資料請求（不是最後一段） | `{tmp_newly_created: false, uploaded_size: N}` |
| 上傳最後一段 | 完整項目，另外多一個 `uploaded_size` 欄位 |
| 完成後用同一個 `tmp_id` 查詢 | `{tmp_newly_created: true, uploaded_size: 0}`（和 large-upload.md §3.3 相同） |

### 7.2 設計前提

| 前提 | 結果 |
|---|---|
| #4 `id:` 路徑 | ✅ `list`（`id:F`）、`get`（`id:X`）、`create`（`id:F/sub`）、`update`（`id:X`）、`upload`（`id:F/x.txt`）、`move`/`delete`（`files=["id:X"]`）全部成功。`get` 和 `list` 用 `id:` 和用一般路徑的回應完全相同。 |
| #5 檔案改名、用 `conflict_action=version` 上傳新內容後，`file_id` 不變 | ✅ 兩種都不變 |
| #6 改名不改 `hash` | ✅ 改名後 `hash` 相同；新內容 `hash` 不同 |
| #7 `version` 上傳保留舊版本 | ✅ `revisions` 1 → 2（改名）→ 3（新內容）。**注意：改名也讓 `revisions` 加 1。** |
| #9 session 過期的錯誤碼 | ❌ **不是 106/107/119。** 見 §7.3。 |
| #10 同一個帳號兩個 session | ✅ 交錯 `list` 各 5 次全部成功；登出 A 之後 B 仍然可以使用 |
| `modified_time` 保留 | ✅ |
| 已刪除的項目不在 `list` 裡（sync-core A7） | ✅ 刪除後 `list` 沒有這個項目 |
| 檔案自己的 `change_id`（sync-core A4） | 改名和用新內容上傳時都會增加（2 次執行：84 → 85 → 86、152 → 153 → 154） |
| `list` 和 `get` 的可見欄位一致（sync-core A1） | ✅ `DriveClient::list` 和 `get` 對同一個檔案和資料夾回傳相同的 `Item`（live 測試 `sync_core_a1_list_and_get_agree_on_visible_fields`） |

### 7.3 和 research / spec 不同的觀察

**(a) `move` 的 `conflict_action="stop"` 會改變 `file_id`。**

| `move` 的方式 | 移動後的 `file_id` | 用舊 `file_id` 呼叫 `get` |
|---|---|---|
| 檔案，`files=["id:X"]`，`conflict_action="stop"`（2 次） | **新的** | 1003 |
| 檔案，`files=["/mydrive/…"]`，`conflict_action="stop"` | **新的** | 1003 |
| 檔案，`files=["id:X"]`，`to_parent_folder` 用一般路徑，`"stop"` | **新的** | 1003 |
| 資料夾，`files=["id:X"]`，`"stop"` | **新的**；它的子項目也是新的 `file_id` | 1003（子項目也是） |
| 檔案，`files=["id:X"]`，`conflict_action="autorename"` | 不變 | 成功 |
| 檔案，`files=["/mydrive/…"]`，`"autorename"` | 不變 | 成功 |
| 資料夾，`files=["id:X"]`，`"autorename"` | 不變；子項目也不變 | 成功 |
| 檔案，沒有送 `conflict_action` | 不變 | 成功 |
| 檔案，`"autorename"`，目的地已經有同名檔案 | 不變，**名稱自動改成 `same (1).txt`**，`errors: []` | — |

所以 §2 的「`file_id` 在移動後不變」只在 `autorename`（或不送 `conflict_action`）時成立。`drive-api.md` 的「`file_id` 在移動和改名後不變 ✅」需要加上這個條件。沒有送 `conflict_action` 時，目的地有同名項目會怎樣，沒有測試。

**(b) 已登出或無效的 session 得到的錯誤碼。**

| 呼叫 | 已登出的 `sid` | 無效的 `sid` | 有效的 `sid`、錯誤的 `synotoken` |
|---|---|---|---|
| `Files get`、`Files list` | **1002** | 1002 | 1002 |
| `TeamFolders list` | **105** | — | — |
| `Tasks get` | **1000**（和「結果已經被讀走」相同） | — | — |
| `Auth logout` | 成功 | — | — |

設計前提 #9 的 106/107/119 一個都沒有出現。session 逾時（106）和被其他登入中斷（107）仍然沒有測試。

另外：完全不帶 `_sid` 呼叫 `Files get`，也得到 1002，訊息是 `get file infomation failed`（`{"error":{"code":1002,"errors":{"line":87,"message":"get file infomation failed"}},"success":false}`）。所以 **1002 不是「session 過期」專用的錯誤碼**，它可能也表示其他的讀取失敗。開發者在 2026-11-09 決定：`syno-drive` 把 `Files` 的 1002 和 `TeamFolders` 的 105 當作 session 過期，重新登入一次並重送一次；重送仍然失敗時，回傳原本的錯誤（見 spec 2611.0004 的「Session 過期的錯誤碼」表）。

**(c) 已刪除（在資源回收筒）的項目，用 `id:` 呼叫 `get` 會成功。** 回應是完整的項目，`removed: true`，`display_path` 以 `/recycle-bin/mydrive/` 開頭，另外有 `original_path` 和 `recycled_time`；`file_id` 和 `parent_id` 不變。用原本的一般路徑或 `id:<parent>/<name>` 呼叫 `get` → 1003。從來沒有存在過的路徑 → 1003。

### 7.4 新登入的 session 偶爾一開始就無效

背景：live 測試平行執行時偶爾失敗（34 次完整執行裡 2 次）。失敗的都是測試用的原始請求層 session（沒有重新登入），錯誤是 1002。用 `tests/live/diag.rs`（`--features live-diag`，每個 session 只登入一次，依序執行）量測：

| 量測 | 結果 |
|---|---|
| 新登入後立刻 `Files get /mydrive`（共 510 次，分 5 輪） | **5 次（約 1%）失敗**：1002；同一個 session 的 `TeamFolders list` 得到 105；2 秒後再試仍然是 1002。登入回應正常（`sid` 86 字元、`synotoken` 13 字元、`did`、`is_portal_port`） |
| 失敗時，下一次新登入 | 都成功 |
| 長時間存在的另一個 session（canary），每一輪都檢查（200 輪，期間新 session 失敗 2 次） | **0 次失敗**：失敗只影響那一個新 session |
| 登出 session A 之後，立刻使用同一個帳號的 session B（30 輪） | 0 次失敗：登出不會影響其他 session |
| 同一個帳號同時 24 個 session | 全部有效 |
| 登出後立刻登入、登出後 2 秒再登入、完全不登出（各 40 次） | 都是 0 次（事件很少，這些樣本太小，不能證明和登出無關，但 canary 證明不是「所有 session 一起失效」） |
| `conflict_action=version` 上傳後立刻 `get`（同一個 session 和新 session，30 輪） | 0 次失敗 |

結論：約 1% 的登入回傳一個從第一個請求就無效的 session，原因不明（NAS 端）。它不會影響其他 session。對產品的影響：`syno-drive` 收到 1002 時重新登入一次並重送（spec 2611.0004），所以已經處理；連續兩次都拿到無效 session 的機率約 0.01%，這時回傳 `Api { code: 1002 }`，由呼叫者的下一個週期重試。測試用的原始請求層 session 現在也在登入後先確認 session 有效，無效時重新登入（最多 3 次）。

## 8. sync-core live 測試（spec 2611.0005）

日期：2026-11-09。`core/sync-core/tests/live.rs`，用 `syno-drive` 的 `DriveClient`（TLS 由 `syno-connect` 用 leaf 憑證的 SHA-256 釘選）。同一個帳號登入兩個 session（A、B）。所有寫入都在新建的 `/mydrive/hm-test-<16 hex>/`，結束時刪除並確認已經不在 My Drive；兩個 session 都已經登出。團隊資料夾只有讀取（`get` 根目錄）。執行 2 次，結果相同，沒有出現 1002。

### 8.1 2611.0005 "Deep change from another session is seen"：另一個 session 的深層變更

A 建立 `hm-test-<r>/1/2/3/4/5/`，第 5 層上傳 `m`、`d`、`s`，用 A 的 `Poller` 列出 My Drive 根目錄和全部 6 層，再輪詢一次。然後 B 在第 5 層上傳新檔案 `n`、用 `conflict_action=version` 上傳新內容到 `m`、刪除 `d`。A 執行一次 `poll_once`。

| 項目 | 結果 |
|---|---|
| A 的 `changes_since`，`hm-test-<r>` 子樹內 | ✅ 正好 3 個：`n`、`m` 在 `updated`，`d` 在 `deleted`。子樹外 0 個 |
| 上層資料夾（`hm-test-<r>`、`1`–`5`）有沒有被送出 | ✅ 沒有。上層資料夾的 `change_id` 改變了，但可見欄位（包括 `modified_time`）沒有改變 |
| 這次輪詢的請求數 | 17（`list_views` 1 + 團隊資料夾 `get` 1 + My Drive 根目錄和 6 層，每層 `list` + `get` 一次，都是一致的列表） |
| 下一次 `poll_once` 的請求數 | ✅ 3，等於基準請求數（2 個 view + 1） |
| `list(第 5 層)` 不包含 `d`（A7） | ✅ |
| `list` 和 `get` 的可見欄位一致（A1） | ✅ 檔案 `m` 和資料夾 `4` 都一致；`change_id` 也一致 |
| B 的上傳讓 `m` 保持同一個 `file_id`（設計前提 #5） | ✅ |

所以設計的 Key assumption 在「同一個帳號的另一個 session、5 層深」成立（A2 的一部分）。不同使用者、網頁介面（2611.0005 "Manual web UI rename is seen"）、官方 client（2611.0005 "Official client change is seen"）、團隊資料夾（2611.0005 "Team folder change is seen"，A3）沒有驗證。

### 8.2 A4：檔案自己的 `change_id`

| 檔案 | B 修改前 | B 修改後 | B 做了什麼 |
|---|---|---|---|
| `m`（第 1 次） | 6058 | 6062 | 上傳新內容 |
| `s`（第 1 次） | 6060 | 6060 | 沒有改變（兄弟檔案 `n` 新增、`d` 刪除） |
| `m`（第 2 次） | 6077 | 6081 | 上傳新內容 |
| `s`（第 2 次） | 6079 | 6079 | 沒有改變 |

和 §7.2 一致：檔案自己的 `change_id` 在自己改變時增加，兄弟改變時不變。資料夾 `4` 的 `change_id`（6063、6082）比 `m` 大，因為之後 `d` 的刪除又讓上層增加（§1）。`sync-core` 的正確性不依賴 A4。

### 8.3 2611.0005 "Manual web UI rename is seen"：Drive 網頁介面（手動）

測試 `web_ui_rename_is_found_by_one_poll` 已經寫好。它需要有人操作，所以只在 feature `live-manual` 下建置：`HM_TEST_ENV_FILE=<.env 的路徑> cargo test -p sync-core --features live-manual --test live -- --ignored --test-threads=1 rename`。開始時它印出步驟：在網頁介面打開 `My Drive > hm-test-<r> > 1 > 2 > 3 > 4 > 5`，把 `rename-me.txt` 改名為 `renamed-in-web-ui.txt`，然後按 Enter。**還沒有執行**：需要開發者操作。
