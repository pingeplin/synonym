# Synology Drive HTTP API 調查

日期：2026-11-09。實測結果請看 [live-probe-2026-11-09.md](live-probe-2026-11-09.md)。

## 兩組 API

- **(A) `entry.cgi`**：`/webapi/entry.cgi` 上的 `SYNO.SynologyDrive.*`。Drive 網頁介面和多數第三方 client 使用這一組。開發用 NAS 上，`SYNO.SynologyDrive.Files` 支援 v1–v11。**已實測。**
- **(B) REST**：`/api/SynologyDrive/default/v1|v2/...`。Drive Server 3.5.2（2025-02-18）加入，需要 DSM 7.2.2 以上。官方文件在 https://office-suite-api.synology.com/（需要登入 Synology Account）。開發用 NAS 上，`v1/login` 和 `v2/login` 都存在（空 body 回傳 JSON 錯誤 400）。其他端點沒有實測。

## 證據來源

- **[Z]** [zbjdonald/synology-drive-api `files.py`](https://github.com/zbjdonald/synology-drive-api/blob/e822dcc/synology_drive_api/files.py)
- **[S]** [eddyvlad/synodrive `openapi_v1.json`](https://github.com/eddyvlad/synodrive/blob/2219426/src/api/openapi_v1.json)（官方 REST v1 spec 的副本）
- **[P]** [sproto `PROTOCOL.md`](https://docs.rs/crate/sproto/0.1.0/source/docs/PROTOCOL.md)（6690 協定的逆向工程）
- **[L]** [DSM Login Web API Guide](https://global.download.synology.com/download/Document/Software/DeveloperGuide/Os/DSM/All/enu/DSM_Login_Web_API_Guide_enu.pdf)，第 14–18 頁
- **[AC]** [ACaiCat/synology-drive](https://github.com/ACaiCat/synology-drive/blob/f573e2b/synology_drive/api.py)（`Tasks` 的用法）
- **[RN]** [Drive 版本說明](https://www.synology.com/api/releaseNote/findChangeLog?identify=SynologyDrive&lang=en-us)

## 登入（[L]）

- 查詢 API：`GET /webapi/query.cgi?api=SYNO.API.Info&version=1&method=query&query=all`，回傳每個 API 的 `path`、`minVersion`、`maxVersion`。
- 登入：`SYNO.API.Auth` v6，參數 `account`、`passwd`、`session=SynologyDrive`、`format=sid`、`enable_syno_token=yes`。之後每個請求帶 `_sid=` 和 header `X-SYNO-TOKEN`。**已實測。**
- 2FA：送 `otp_code`。錯誤 403 = 需要 OTP，404 = OTP 錯誤，406 = 強制使用 2FA。
- 記住裝置：登入時送 `enable_device_token=yes&device_name=X`，保存回傳的 `did`。之後登入送 `device_name` 和 `device_id=<did>`，就不用 OTP。**沒有實測**（測試帳號沒有開啟 2FA）。
- 登出：`SYNO.API.Auth` v6 `logout`，`session=SynologyDrive`。**已實測。**

## `entry.cgi` API 表

`SYNO.SynologyDrive.Files` 的 `requestFormat` 是 `JSON`：字串參數要加上 JSON 引號，例如 `path="/mydrive"`。

| 操作 | API / method / 版本 | 主要參數 | 實測 |
|---|---|---|---|
| 列出團隊資料夾 | `TeamFolders` `list` v1 | `offset`, `limit` | ✅ |
| 列出資料夾 | `Files` `list` v2 | `path`, `offset`, `limit`, `sort_by`, `sort_direction` | ✅ |
| 讀取單一項目 | `Files` `get` v3 | `path` | ✅ |
| 下載 | `Files` `download` v2 | `files=["id:<file_id>"]`, `force_download=true`；支援 HTTP Range | ✅ |
| 上傳 | `Files` `upload` v2 | multipart 欄位 `file`；`path`=完整目標路徑，`type="file"`，`conflict_action="version"` | ✅ |
| 建立資料夾 | `Files` `create` v2 | `path`, `type="folder"`, `conflict_action` | ✅ |
| 改名 | `Files` `update` v2 | `path`, `name` | ✅ |
| 移動 | `Files` `move` v2 | `files=[...]`, `to_parent_folder="id:<file_id>"`, `conflict_action`；非同步 | ✅ |
| 刪除 | `Files` `delete` v2 | `files=[...]`, `permanent=false`（移到資源回收筒）；非同步 | ✅ |
| 查詢非同步工作 | `Tasks` `get` v1 | `task_id="task-N"` | ✅ |

路徑格式（[S]）：`id:<file_id>`、`id:<file_id>/name`、`/mydrive/...`、`/team-folders/<name>/...`。

`Files get` v3 的項目欄位（實測）：`access_time, adv_shared, app_properties, capabilities, change_id, change_time, content_snippet, content_type, created_time, disable_download, display_path, dsm_path, enable_watermark, encrypted, file_id, force_watermark_download, hash, image_metadata, in_disconnected_cold_tier, labels, max_id, modified_time, name, node_locking, owner, parent_id, path, permanent_link, properties, removed, revisions, shared, shared_with, size, starred, support_remote, sync_id, sync_to_device, transient, type, version_id, watermark_version`。

## 變更偵測

- 兩組 HTTP API 都**沒有找到**變更 feed 或 cursor。這是「沒有找到」，不是「證明不存在」。
- 官方桌面 client 使用 port 6690 的 `long_poll` 和 `pull_event`（[P] §7）。這是逆向工程得來的，沒有官方文件。
- REST webhook（`POST /webhooks`）需要「app integration」的 `app_id`，很可能要管理員設定，payload 格式不明。
- **採用：`change_id` 輪詢。** 實測證明 `change_id` 是以子樹為單位的變更計數器。詳細結果請看 [live-probe-2026-11-09.md](live-probe-2026-11-09.md)。

## 已驗證 / 未驗證

| 項目 | 狀態 |
|---|---|
| 登入、列出、讀取、下載、上傳、建立、改名、移動、刪除 | ✅ 實測 |
| `change_id` 是子樹變更計數器 | ✅ 實測 |
| `file_id` 在改名後不變（資料夾和檔案） | ✅ 實測（檔案：[live-probe](live-probe-2026-11-09.md) §7.2） |
| `file_id` 在移動後不變 | ⚠️ 只有 `conflict_action="autorename"` 或不送時成立；`"stop"` 會產生新的 `file_id`（包括子項目）（[live-probe](live-probe-2026-11-09.md) §7.3a） |
| `file_id` 在 `conflict_action=version` 上傳新內容後不變（設計前提 #5） | ✅ 實測（§7.2） |
| 改名不改 `hash`（設計前提 #6） | ✅ 實測（§7.2） |
| `version` 上傳保留舊版本（設計前提 #7） | ✅ `revisions` 加 1；改名也加 1（§7.2） |
| `get`、`list`、`create`、`update`、`upload`、`move`、`delete` 接受 `id:` 路徑（設計前提 #4） | ✅ 實測（§7.2） |
| 同一個帳號同時有兩個 session（設計前提 #10） | ✅ 實測（§7.2）；24 個同時存在也都有效；登出一個 session 不影響其他 session（§7.4） |
| 新登入的 session 偶爾一開始就無效 | ⚠️ 約 1%（510 次裡 5 次），只影響那個新 session；由重新登入一次處理（§7.4） |
| Session 過期的錯誤碼 106/107/119（設計前提 #9） | ❌ 已登出的 session：`Files` 1002、`TeamFolders` 105、`Tasks get` 1000（§7.3b）。逾時和被中斷的情況沒有測試 |
| `Files` 1003 = 項目不存在 | ✅ 從來沒有存在過的路徑（§7.3c） |
| 已刪除的項目，`get id:` 回傳 `removed: true`，不是錯誤 | ✅ 實測（§7.3c）；`list` 不回傳已刪除的項目 |
| 登入回應有 `did`（沒有 2FA 也有） | ✅ 實測（§7.1） |
| `Files list` 回應有 `total` | ✅ 實測（§7.1） |
| 登入用 `POST` body；控制請求用 `POST` form body + `_sid` 在 query | ✅ 實測（§7.1） |
| 下載支援 HTTP Range | ✅ 實測 |
| `Tasks get` 的用法和「只能讀一次」 | ✅ 實測 |
| REST v1/v2 端點存在 | ✅ 實測（只測 login） |
| 2FA OTP 和 device token（設計前提 #8）；Auth 錯誤碼 403、404、406 | 403、404、OTP 登入和 device token 登入：✅ 2026-11-13 實測（2611.0004 "Live two-factor sign-in flow"）。406：❌ 沒有實測（2611.0004 "Live enforced two-factor error code" 需要一個被強制 2FA、但還沒有設定 2FA 的帳號） |
| Auth 錯誤碼 400（錯誤的密碼） | ✅ 2026-11-13 實測（2611.0004 "Live wrong password error code"）：400 |
| 上傳是否保留 `modified_time` | ✅ 實測：放在 query string，Unix 秒（[large-upload.md](large-upload.md)） |
| 分段或續傳上傳（HTTP） | ✅ 實測：`upload` v2 + `SLICEUPLOAD` header（[large-upload.md](large-upload.md)） |
| 上傳大小限制（設計前提 #14 的一部分） | ❌ 沒有文件，也沒有實測 |
| 未完成的暫存檔保留多久（設計前提 #14） | ✅ 下限：鎖解除後至少 120 分鐘（2611.0004 "Live temporary upload retention is observed"，每 15 分鐘查詢一次，`uploaded_size` 不變）。查詢可能延長保留時間，所以只是下限（[large-upload.md](large-upload.md) §3.4） |
| webhook payload 和 `app_id` | ❌ 沒有實測 |
