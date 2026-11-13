# NAS 錯誤碼實測：配額、不合法名稱、沒有寫入權限（2026-11-13）

日期：2026-11-13。環境：開發用 NAS，Synology Drive Server 4.0.4-27894（`SYNO.SynologyDrive.Info` `get` 回報 `version: {major 4, minor 0, hotfix 4, build 27894}`；這個 API 不回報 DSM 版本）。`SYNO.SynologyDrive.Files` v1–v11、`Info` v1–v2、`Tasks` v1、`TeamFolders` v1。

目的：找出 `core/syno-drive/src/error.rs` 的 `MEASURED` 表還缺的三類錯誤碼（`QuotaExceeded`、`IllegalName`、`PermissionDenied`），以及 `Info quota` 的 `used` 是什麼。

## 方法

- 兩個測試帳號，都不是管理員，都沒有 2FA：**帳號 A**（沒有配額）和**帳號 B**（配額 1024）。
- 請求的形狀和 `syno-drive` 相同（`raw.rs`）：
  - 控制請求：`POST entry.cgi`，`api`、`method`、`version`、`_sid` 在 query string，參數在 form body（值用 JSON 編碼），header `X-SYNO-TOKEN`。
  - 上傳：`Files upload` v2，multipart 欄位 `path`、`type=file`、`conflict_action=version`、`file`；header `X-TMP-FILE`、`X-TYPE-NAME: SLICEUPLOAD`、`X-FILE-CHUNK-END`；query `modified_time`。和 `DriveClient` 一樣，每一段之前先送空的查詢，每段 32 MiB，最後一段 `X-FILE-CHUNK-END: true`。
  - 路徑都用 `id:<parent>/<name>`；改名用 `Files update` v2 `path="id:<id>"`、`name`；移動和刪除用 `Files move`/`delete` v2，再用 `Tasks get` v1 讀結果。
  - `Info quota` v2 用 `GET`，參數全部在 query string。
- 工具：Python 驅動 `/usr/bin/curl -K -`（設定從 stdin 進入），先比對憑證 SHA-256，再用 `--pinnedpubkey`。
- 所有寫入只在每個帳號的 `/mydrive/synonym-probe-<random>/` 裡。唯一的例外是第 3 節：對唯讀團隊資料夾 `video` 送出預期會被拒絕的請求（全部被拒絕，`video` 的子項目清單前後相同）。
- 每一個失敗的回應都是 **HTTP 200**，內容是 `{"success": false, "error": {"code": N, "errors": {"line": L, "message": "…"}}}`。下面的表格記錄 `code` 和 `errors.message`（`line` 寫在括號裡）。

## 結論

| 類別 | 實測結果 | 可以放進 `MEASURED` 嗎 |
|---|---|---|
| `QuotaExceeded` | `Files` **1016**，`upload` 的**最後一段**（`X-FILE-CHUNK-END: true`），訊息 `protocol error, reason = 'quota check: quota full'` | 可以。只在超過配額時看到（1 次） |
| `IllegalName` | `Files` **1032**（保留名稱，`create` 和 `upload`）和 `Files` **1035**（名稱超過 255 bytes，`create` 和 `upload`）。其他不合法的形狀（`\`、`.`、`..`）得到通用的 1000 或 1002 | 1032 和 1035 可以。1000 和 1002 不可以（見 §2.3） |
| `PermissionDenied` | `Files` **1002**，`create`、`upload`、`update` 都是；`move` 的工作結果也是 1002 | **沒有專用的錯誤碼。** 1002 也是「session 已登出」和「改名成 `\`、`.`、`..`」的錯誤碼（見 §3.2） |

## 1. 配額（帳號 B）

### 1.1 `Info quota` 的 `used`

`Info quota` v2 的 `share_list` 裡，`is_home: true` 的那一項是 My Drive。帳號 B：`quota: 1024`，開始時 `used: 0`。

| 時間點 | 已經上傳的 bytes | `used` |
|---|---|---|
| 開始 | 0 | 0 |
| 上傳 1 個 40 MiB 檔案後，立刻 | 41 943 040 | 40 |
| 30 秒後 | 同上 | 40 |
| 這個檔案進資源回收筒後（`permanent=false`），立刻和 30 秒後 | — | **0** |
| 永久刪除後 | — | 0 |
| 第 1–5 個 200 MiB 檔案之後，每次立刻讀 | 209 715 200 × N | 200、400、600、800、1000 |
| 再加上 2 個 1 KB 檔案，並且用 1 KB 的新版本取代第 1 個 200 MiB 檔案之後（30 秒和 2 分鐘後讀） | — | 800.0078125 |

結論：

- `used` 是**真實的用量**，上傳完成後**立刻**更新（沒有看到延遲）。
- 單位是 **MiB**（1 048 576 bytes）：1 048 576 000 bytes → `used: 1000`。如果單位是 MB（10⁶ bytes），應該是 1048.576。所以 `quota: 1024` 是 1024 MiB = 1 GiB。
- `used` 是浮點數。最小的增加量看起來是 4 KiB（1 個 1 KB 檔案 = 0.00390625 MiB）。
- **資源回收筒裡的項目不算用量。** 用 client 的刪除方式（`permanent=false`）之後，`used` 立刻減少。
- **舊版本不算用量。** 用 1 KB 的新版本取代 200 MiB 的檔案後，`used` 減少 200（`Info get` 回報 `enable_mydrive_versioning: true`、`mydrive_keep_versions: 8`）。
- 被拒絕的 `SLICEUPLOAD` 暫存檔不算用量（§1.2）。
- 沒有配額的帳號 A：`quota: 0`，`used` 也是真實的用量（測試前 0，測試後 0.00390625）。

### 1.2 超過配額的上傳

第 6 個 200 MiB 檔案（這時 `used: 1000`，剩下 24 MiB）：

| 請求 | 結果 |
|---|---|
| 每一段之前的查詢（7 次） | 成功 |
| 第 1–6 段，各 32 MiB，`X-FILE-CHUNK-END: false`（共 201 326 592 bytes） | **全部成功** |
| 最後一段（8 MiB），`X-FILE-CHUNK-END: true` | HTTP 200，`{"error": {"code": 1016, "errors": {"line": 201, "message": "protocol error, reason = 'quota check: quota full'"}}, "success": false}` |
| 之後用同一個 `X-TMP-FILE` 再查詢 | `success: true`（沒有 1054 鎖；`uploaded_size` 的值沒有記錄） |
| `Files get` 目標路徑 | 1003（檔案沒有建立） |
| `used`（立刻、30 秒、2 分鐘） | 沒有因為這次失敗而增加 |

結論：

- 配額只在**完成檔案時**檢查（最後一段）。中間的每一段都被接受。所以 client 會先送出整個檔案，最後才得到錯誤。
- 錯誤是 `SYNO.SynologyDrive.Files` `upload` 的 **1016**。這個錯誤碼在其他測試都沒有出現。
- client 可以在上傳前用 `Info quota` 比較 `quota - used` 和檔案大小（單位 MiB；`quota: 0` 表示沒有配額），避免白白上傳。

### 1.3 還沒滿的時候（`used: 1000`，剩下 24 MiB）

| 操作 | 結果 |
|---|---|
| 上傳 1 KB 檔案 | 成功 |
| 上傳 0 byte 檔案 | 成功 |
| 建立資料夾 | 成功 |
| 改名 200 MiB 的檔案 | 成功 |
| 用 1 KB 的新版本取代 200 MiB 的檔案 | 成功，`used` 減少 200 |

這些操作是在第 6 個檔案被拒絕之後做的，但是那時配額還剩下 24 MiB。所以它們**不能**說明「配額完全用完時」的結果（見「沒有涵蓋」）。

## 2. 不合法的名稱（帳號 A）

每個名稱做 3 個操作，各在自己的資料夾裡：建立資料夾（`Files create`）、上傳 1 KB 檔案（`Files upload`）、把一個已經存在的檔案改成這個名稱（`Files update`）。上傳失敗時，空的查詢都成功，失敗都發生在**最後一段**（`X-FILE-CHUNK-END: true`）。「儲存的名稱」是之後 `Files list` 讀到的名稱。

### 2.1 結果

| 名稱 | `create` | `upload` | `update`（改名） |
|---|---|---|---|
| `a:b.txt`、`a*b.txt`、`a?b.txt`、`a"b.txt`、`a<b.txt`、`a>b.txt`、`a\|b.txt` | 成功，名稱不變 | 成功，名稱不變 | 成功，名稱不變 |
| `a\b.txt` | **1000** `create folder failed`（line 101） | **1000** `protocol error, reason = 'Invalid path'`（line 201） | **1002** `update file information failed`（line 190） |
| `a/b.txt` | 成功：建立資料夾 `a`，裡面再建立資料夾 `b.txt` | 成功：建立資料夾 `a`，裡面是檔案 `b.txt` | **1000** `update file information failed`（line 190） |
| 結尾是點（`trail-dot.`） | 成功。回應的 `name` 是 `trail-dot.`，但是 `list` 讀到 **`trail-dot`**（結尾的點被去掉） | 同左 | 成功，`list` 讀到 `trail-dot.`（**保留**） |
| 結尾是空白（`trail-space␠`） | 成功。回應的 `name` 有空白，`list` 讀到 **`trail-space`**（被去掉） | 同左 | 成功，`list` 讀到 `trail-space␠`（**保留**） |
| 開頭是空白（`␠lead-space`） | 成功，保留 | 成功，保留 | 成功，保留 |
| `.` | **1000** `create folder failed` | **1000** `… 'Invalid path'` | **1002** `update file information failed` |
| `..` | **1000** `create folder failed` | **1000** `… 'Invalid path'` | **1002** `update file information failed` |
| 空字串 | **1022** `create folder failed`（路徑變成上層資料夾本身，它已經存在） | **成功，但是位置錯誤**：路徑 `id:<parent>/` 指向上層資料夾本身，NAS 自動改名，在上層資料夾的**旁邊**建立檔案 `<上層名稱> (1)` | 成功，但是名稱沒有改變 |
| 256 個 ASCII 字元（256 bytes） | **1035** `create folder failed` | **1035** `protocol error, reason = 'blacklist filter it by path'` | **1000** `update file information failed` |
| 86 個中文字（258 bytes） | **1035** | **1035**（同上） | **1000** |
| 255 個 ASCII 字元；85 個中文字（255 bytes） | 成功 | 成功 | 成功 |
| 控制字元（`ctl` + U+0001 + `char.txt`） | 成功，保留 | 成功，保留 | 成功，保留 |
| emoji（`emoji-😀.txt`） | 成功 | 成功 | 成功 |
| `CON` | 成功 | 成功 | 成功 |
| `~$temp.docx` | 成功 | 成功 | 成功 |
| `desktop.ini`、`.DS_Store`、`Thumbs.db`、`@eaDir`、`@tmp`、`#recycle`、`#snapshot`、`.SynologyWorkingDirectory` | **1032** `create folder failed`（line 101） | **1032** `protocol error, reason = 'blacklist filter it by path'`（line 201） | **成功**，檔案真的改成這個名稱 |

### 2.2 規則

- NAS **不拒絕** Windows 的不合法字元（`: * ? " < > |`）、控制字元、emoji、`CON`、`~$` 開頭、開頭的空白。
- 名稱的上限是 **255 bytes（UTF-8）**，不是 255 個字元。超過時 `create` 和 `upload` 得到 **1035**。
- 有一份保留名稱清單（blacklist）。`create` 和 `upload` 得到 **1032**。測到的名稱：`desktop.ini`、`.DS_Store`、`Thumbs.db`、`@eaDir`、`@tmp`、`#recycle`、`#snapshot`、`.SynologyWorkingDirectory`。清單的完整內容不明。
- **`update`（改名）不檢查 blacklist**：可以把檔案改名成 `@eaDir`、`#recycle` 等。它也不去掉結尾的點和空白。
- `create` 和 `upload` 會去掉名稱結尾的點和空白，但是回應裡的 `name` 還是原本的名稱。所以 client 不能相信回應的 `name`；之後 `list` 讀到的名稱不同。
- 名稱裡的 `/` 是路徑分隔。`create` 和 `upload` 會**自動建立中間的資料夾**（§4 也看到）。
- `\`、`.`、`..` 沒有專用的錯誤碼：`create`/`upload` 是 1000，`update` 是 1002。
- 空的名稱不會被拒絕，而且上傳會把檔案放到錯誤的位置。client 必須自己擋下空的名稱。

### 2.3 哪些錯誤碼可以代表 `IllegalName`

| `(api, code)` | 看到的情況 | 判斷 |
|---|---|---|
| `Files` 1032 | 只在保留名稱看到（`create` 8 次、`upload` 8 次） | 可以 |
| `Files` 1035 | 只在名稱超過 255 bytes 看到（`create` 2 次、`upload` 2 次） | 可以 |
| `Files` 1000 | `\`、`.`、`..`（`create`、`upload`）；`a/b.txt` 和太長的名稱（`update`）。**但是** `Files delete` 的工作結果 `Commit RemoveFileSystem failure`（§5.2）也是 1000（另一個 API `Tasks` `get` 的「結果已經被讀走」也用 1000） | 不可以：通用的失敗 |
| `Files` 1002 | `\`、`.`、`..`（`update`）。**但是**沒有寫入權限（§3）和已登出的 session 也是 1002 | 不可以 |
| `Files` 1022 | 已經有同名項目（`create`，§4）。空的名稱也得到它 | 是「名稱衝突」，不是不合法名稱 |

## 3. 沒有寫入權限（帳號 A，團隊資料夾 `video`）

### 3.1 先確認 capabilities

`TeamFolders list` 和 `Files get`（`id:<video 的根>`）對 `video` 都回報：`can_write: false`、`can_rename: false`、`can_delete: false`、`can_organize: false`、`can_comment: false`、`can_share: false`、`can_encrypt: false`；`can_read`、`can_download`、`can_preview`、`can_sync` 是 `true`。用來測試改名的那個子項目（一個資料夾）也是同樣的值。

### 3.2 結果

| 操作 | 輸入 | api / method | 結果 |
|---|---|---|---|
| 建立資料夾 | `id:<video>/synonym-probe-<r>` | `Files` `create` v2 | **1002** `create folder failed`（line 101） |
| 上傳 1 KB | `id:<video>/synonym-probe-<r>.txt` | `Files` `upload` v2 | 查詢成功；最後一段 **1002** `protocol error, reason = 'no write permission'`（line 201） |
| 改名既有的子項目 | `id:<子項目>`，`name=synonym-probe-<r>` | `Files` `update` v2 | **1002** `update file information failed`（line 190） |
| 把自己的檔案移進 `video` | `files=["id:<檔案>"]`，`to_parent_folder="id:<video>"`，`autorename` | `Files` `move` v2 | 呼叫本身 `success: true`；`Tasks get` 的 `result.errors`：**1002** `no permission`（`context` 有 `file_type`、`name`、`path`） |
| 刪除不存在的子路徑 | `files=["id:<video>/synonym-probe-<r>-missing"]`，`permanent=false` | `Files` `delete` v2 | 呼叫本身 `success: true`；`result.errors`：**1003** `Invalid path`（先檢查存在，所以看不到權限錯誤） |

沒有任何請求意外成功。測試後 `video` 的子項目 `file_id` 清單和測試前相同。

結論：

- 沒有寫入權限時，`Files` 的 `create`、`upload`、`update` 和 `move` 的工作結果都是 **1002**。
- **1002 不是權限專用的錯誤碼。** 同一個錯誤碼也出現在：已登出或沒有 session（[live-probe-2026-11-09.md](live-probe-2026-11-09.md) §7.3b）、把檔案改名成 `\`、`.`、`..`（§2.1）。
- 只有 `errors.message` 不同：上傳是 `… 'no write permission'`，`move` 是 `no permission`。`create` 和 `update` 的訊息是通用的（`create folder failed`、`update file information failed`），和其他原因的訊息相同。`raw.rs` 目前只保留 `code`，不保留 `errors.message`。
- `syno-drive` 現在把 `Files` 1002 當作 session 過期：先重新登入一次，再重送一次，之後回傳 `Api { code: 1002 }`。所以對唯讀資料夾的每一次寫入，都會多一次登入。可以用 capabilities（`can_write`、`can_rename`、`can_delete`）在送出請求前就擋下，這是比較可靠的判斷。
- 2026-11-13 的決定（專案負責人：「用資料夾權限判斷」）：`syn-ffi` 在寫入得到 `Files` 1002 以後，用一次 `get` 讀取資料夾（改名時是項目自己）的 capabilities，沒有權限時回報 `PermissionDenied`。規則和每個操作的表格在 spec 2611.0006「沒有寫入權限的判斷」。
- 2026-11-13 的第二個決定（專案負責人：「可以先查權限的話就應該先查權限」）：建立資料夾、上傳新檔案、改名在**第一次**得到 `Files` 1002 時，`syno-drive` 先用同一個 session 送這個 `get`，然後才決定要不要重新登入。沒有權限時不重新登入、不重送。所以上面「多一次登入」只剩下這個規則不套用的操作（刪除、修改內容、`move` 呼叫本身、讀取）。請求順序在 spec 2611.0004「重新登入之前先問」和 2611.0006「先問，再重新登入」。
- 對既有項目的**刪除**沒有測試（如果意外成功會損壞真實資料）。

## 4. 其他情況（帳號 A）

| 操作 | 輸入 | api / method | 結果 |
|---|---|---|---|
| 上傳到不存在的上層資料夾 | `id:<parent>/no-such-dir/x.txt` | `Files` `upload` v2 | **成功**：自動建立 `no-such-dir` |
| 在不存在的上層資料夾建立資料夾 | `id:<parent>/no-such-dir/sub` | `Files` `create` v2 | **成功**（中間的資料夾自動建立） |
| 改名成已經存在的名稱 | `second.txt` → `first.txt` | `Files` `update` v2 | **成功**，自動改名：`first (1).txt` |
| 改名成只有大小寫不同的名稱 | → `FIRST.TXT`（已經有 `first.txt`） | `Files` `update` v2 | **成功**，自動改名：`FIRST (1).TXT`。所以名稱比較**不分大小寫** |
| 改名成自己現在的名稱 | `first.txt` → `first.txt` | `Files` `update` v2 | 成功，名稱不變 |
| 建立已經存在的資料夾 | 同名資料夾已經存在 | `Files` `create` v2 | **1022** `create folder failed`（line 101） |
| 建立資料夾，同名的是檔案 | | `Files` `create` v2 | **1022** |
| 上傳檔案，同名的是資料夾 | `conflict_action=version` | `Files` `upload` v2 | **成功**，自動改名：`dir (1)` |
| 改名不存在的 `id` | `id:1` | `Files` `update` v2 | **1003** `update file information failed`（line 190） |
| 上傳或建立資料夾，上層 `id` 在**資源回收筒**裡 | `id:<已刪除的資料夾>/new.txt`、`…/dir` | `Files` `upload` / `create` v2 | **成功**。NAS 在原本的路徑**重新建立一個同名的資料夾**（新的 `file_id`），把新項目放在裡面；回應的 `removed: false`。原本的資料夾仍然在資源回收筒 |
| 上傳既有子項目的新版本，上層 `id` 在資源回收筒裡 | `id:<已刪除的資料夾>/child.txt` | `Files` `upload` v2 | **成功**，結果同上（在重新建立的資料夾裡是新檔案） |
| 改名資源回收筒裡的項目 | `id:<已刪除資料夾的子項目>` | `Files` `update` v2 | **1003** `update file information failed`（line 190） |
| 上傳，上層 `id` 已經永久刪除 | `id:<不存在的 id>/new.txt` | `Files` `upload` v2 | 查詢成功；最後一段 **1003** `protocol error, reason = 'failed to query node'`（line 201） |
| 建立資料夾，上層 `id` 已經永久刪除 | `id:<不存在的 id>/dir` | `Files` `create` v2 | **1003** `create folder failed`（line 101） |
| 永久刪除還沒進資源回收筒的項目 | `permanent=true` | `Files` `delete` v2 | `result.errors`：**1004** `can not delete existing file permanently` |
| 永久刪除已經在資源回收筒的項目 | `files=["id:<id>"]`，`permanent=true` | `Files` `delete` v2 | 成功；之後 `get id:<id>` 是 1003 |

`syno-drive` 的路徑都是 `id:<parent>/<name>`。所以它會遇到的「上層不存在」是：上層已經永久刪除 → **1003**（已經在 `MEASURED`，`NotFound`）；上層在資源回收筒 → **沒有錯誤**，NAS 重新建立資料夾。

`Files` 1022 在 [live-probe-2026-11-09.md](live-probe-2026-11-09.md) §4 已經出現過（`move` 用 `conflict_action="stop"`，訊息 `file operation is stopped`）。兩次都是「目的地已經有同名項目」。

## 5. 清理和意外的情況

### 5.1 清理的證據

| 項目 | 帳號 A | 帳號 B |
|---|---|---|
| 刪除 `synonym-probe-<r>`（`permanent=false`） | 第 1 次失敗（§5.2），第 2 次成功；`get id:` → `removed: true` | 成功；`get id:` → `removed: true` |
| 永久刪除自己在資源回收筒的資料夾（`files=["id:<id>"]`，`permanent=true`） | 成功；`get id:` → 1003 | 成功；`get id:` → 1003 |
| `/mydrive` 的子項目 | 沒有 `synonym-probe-` 開頭的項目 | `file_id` 清單和測試前相同 |
| `used` | 測試前 0，測試後 **0.00390625**（多 4 KiB；約 25 分鐘後和第二輪測試後仍然相同） | 測試前 0，測試後 **0** |
| `video` | 子項目 `file_id` 清單前後相同 | 沒有碰 |
| 登出 | 每一個 session 都 `logout` 成功 | 每一個 session 都 `logout` 成功 |

沒有清空任何資源回收筒；只永久刪除自己的暫時資料夾。

### 5.2 意外的情況

- **刪除失敗一次（`Files` `delete`，工作結果 1000）。** 帳號 A 測試結束時刪除整個暫時資料夾（74 個項目），`Tasks get` 回報 `{"code": 1000, "message": "Commit RemoveFileSystem failure", "context": {"file_type": "dir", …}}`。資料夾和內容都還在。大約 1 分鐘後，先刪除它唯一的子資料夾（成功），再刪除它本身（成功）。原因不明，沒有重現。失敗之前的操作是被拒絕的 `move`（§3.2）和 `video` 的 `list`。
- **剛登入的 session 不能用（1 次）。** 帳號 B 的一次登入成功後，第一個請求 `Info quota` 得到 `{"error": {"code": 119}}`（沒有 `errors`），同一個 session 的 `Files get /mydrive` 也失敗（錯誤碼沒有記錄）。登出後重新登入就正常。這和 [live-probe-2026-11-09.md](live-probe-2026-11-09.md) §7 記錄的「新登入後約 1% 失敗」是同一類情況。這是第一次實際看到 **119**（在 `SYNO.SynologyDrive.Info` `quota`）。
- **帳號 A 的 `used` 沒有回到開始的值。** 第一輪測試（§2–§4）後多了 0.00390625 MiB（4 KiB），正好是 1 個 1 KB 檔案的用量。暫時資料夾已經永久刪除，`/mydrive` 裡沒有多的項目，所以這個項目用 Drive API 看不到，也不能用 API 清除。原因不明。第二輪測試（§4 的「上層 `id` 在資源回收筒裡」）前後都是 0.00390625，沒有再增加。帳號 B 被配額拒絕的 192 MiB 暫存檔沒有留下用量，所以原因很可能不是被拒絕的上傳。
- 第二輪測試刪除暫時資料夾時沒有失敗。

## 沒有涵蓋

- **配額完全用完時**的 1 KB 上傳、0 byte 上傳、建立資料夾。測試時還剩下 24 MiB，這些操作都成功。要測試它，需要再上傳約 1 GiB，會超過這次核准的總量（1.5 GB）。
- 被配額拒絕之後，暫存檔的 `uploaded_size`，以及暫存檔保留多久。
- 團隊資料夾的配額（`share_quota`）和整個儲存空間已滿的情況。
- 對唯讀資料夾裡既有項目的 `delete`，和把唯讀資料夾裡的項目 `move` 出去（意外成功會損壞真實資料）。
- 不能讀取的資料夾（`can_read: false`）。
- blacklist 的完整清單；`move` 到保留名稱；名稱的 Unicode 正規化（NFC / NFD）。
- client 固定使用的版本以外的 API 版本。
- §5.2 的刪除失敗（1000）的原因。
- 所有結果都只在一台 NAS、一個 Drive 版本上量測。除了表格裡寫明次數的項目，每個結果只量測 1 次。
