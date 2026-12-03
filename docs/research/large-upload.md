# 大檔上傳調查（分段、續傳、不阻塞）

日期：2026-11-09。環境：開發用 NAS，DSM 7.x，Synology Drive Server 4.0.4-27894，`SYNO.SynologyDrive.Files` v1–v11。使用沒有開啟 2FA 的測試帳號。所有寫入只在 `/mydrive/hm-probe-upload/`，測試後已經刪除。

## 結論

- Drive 網頁介面**沒有**另外的上傳 API。它使用 `SYNO.SynologyDrive.Files` `upload` v2，再加上 DSM 的 `SLICEUPLOAD` header 機制。
- `SLICEUPLOAD` 可以**分段上傳**和**續傳**。伺服器用 client 自己產生的 `X-TMP-FILE` 識別一個暫存檔，然後把每個請求的內容**接在後面**（append）。
- 沒有 offset 參數。伺服器**盲目接上**收到的 bytes。所以每次續傳前，一定要先查詢 `uploaded_size`。
- **只有 v1–v7 會接上。** v8–v11 和 REST v1 每個請求都**取代**暫存檔內容。實作必須固定使用 v2（和網頁介面相同）。
- **連線中斷後，暫存檔會被鎖住約 10 分鐘**（錯誤 1054 `blocked by flock`）。鎖解除後，已經收到的 bytes 都還在，可以從 `uploaded_size` 繼續。
- 上傳期間，其他 API 呼叫（同一個 session 或不同 session，只要是另一條 TCP 連線）**沒有被阻塞**。
- `modified_time`（Unix 秒）會被保留。

## 1. 網頁介面怎麼上傳

來源：`https://<NAS>/webman/3rdparty/SynologyDrive-Drive/synodrive_common.js`。搜尋 `Ext.define("SYNO.SDS.Drive.Task.Upload"`、`SLICEUPLOAD`、`X-TMP-FILE`、`X-FILE-CHUNK-END`、`tmp_newly_created`、`uploaded_size`。檔案清單在 `.../SynologyDrive-Drive/config`（`drive_bundle.js`、`synodrive_common.js`、`synodrive.js`）。

API 描述表（同一個檔案，搜尋 `upload_files:`）：

```
upload_files: {api:"SYNO.SynologyDrive.Files", method:"upload", version:2, uploadAttr:"file"}
upload_files_from_nas: {api:"SYNO.SynologyDrive.Files", method:"upload_from_dsm", version:2}
```

三個 bundle 裡都沒有 `SYNO.SynologyDrive.Upload`、`SYNO.FileStation.Upload`、`upload_type`、`Content-Range`。

`SYNO.SDS.Drive.Task.Upload` 的流程：

1. `_start`：產生 `tmpFile` = 32 個隨機 hex 字元。
2. `_upload` 第一步（查詢）：送出空的 `file`（`new Blob([])`），header：
   - `X-TMP-FILE: <tmpFile>`
   - `X-TYPE-NAME: SLICEUPLOAD`
   - `X-FILE-CHUNK-END: false`

   回應 `{tmp_newly_created, uploaded_size}`。
3. `_upload` 第二步：送出 `file.slice(uploaded_size)`（剩下的全部），`X-FILE-CHUNK-END: true`。回應是完整的檔案項目。
4. 錯誤處理（`_onFinished`）：先檢查 HTTP `status === 0`。如果是，就直接失敗（錯誤 10000 或 10001），**不重試**。否則再檢查 `_isResumeUploadError`：錯誤碼 `1054` 或訊息 `network error` → 500 ms 後重新從第 2 步開始（重新查詢 `uploaded_size`）。這個重試**沒有次數上限**。所以連線中斷後，網頁介面會每 500 ms 重試一次，直到鎖解除（約 10 分鐘）。使用者看到的就是「上傳卡住」。
5. 特殊情況：如果已經開始上傳，而查詢得到 `uploaded_size == 0` 和 `tmp_newly_created == true`，表示上一次的最後請求其實已經完成。這時改用 `Files get`（`get_file`）讀取結果（`_expectFinished`）。
6. 上傳請求的 timeout 是 `864e5` ms（24 小時）。

參數：`path`（完整目標路徑）、`type="file"`、`conflict_action="version"`、`modified_time = file.lastModified / 1000`（秒，可能有小數）、`mute`（資料夾上傳的子項目為 `true`）。

請求編碼（來源：`synoSDSjslib/dist/sds.bundle.js` 搜尋 `html5upload`；`scripts/synowebapi.js/synowebapi.min.js` 搜尋 `formData`）：

- `api`、`method`、`version`，和非字串參數（`modified_time`、`mute`）放在 URL query string，值用 JSON 編碼。
- 字串參數（`path`、`type`、`conflict_action`）放在 multipart 欄位，**不加** JSON 引號。
- `file` 是 multipart 檔案欄位。

所以網頁介面不會切成很多段。它用一個長請求送出剩下的全部內容，靠伺服器保存已收到的 bytes 來續傳。

## 2. API 版本和 REST

| 版本 | 帶 `SLICEUPLOAD` 的行為（實測） |
|---|---|
| `upload` v1–v7 | 接上（append）。空 body 查詢會回傳目前大小。 |
| `upload` v8–v11 | 每個請求**取代**暫存檔內容。空 body 查詢回傳 `uploaded_size: 0`。最後的檔案只有最後一個請求的內容，而且只有 1 個版本（`revisions: 1`），所以不是每個請求各自變成一般上傳。 |
| REST `PUT /api/SynologyDrive/default/v1/files/upload` | 和 v8–v11 一樣（取代）。spec 標示 `x-syno-version: 10`。 |

- REST spec（eddyvlad/synodrive `openapi_v1.json`）把這個端點描述為 "Simple upload a file."。spec 裡沒有 `X-TMP-FILE`、chunk 或 offset。回應有 `uploaded_size` 欄位。
- 在 v10 加上 `offset` query 參數：沒有作用（最後大小仍是最後一段）。
- REST 端點接受 `_sid` query 參數和 `X-SYNO-TOKEN` header（實測可以上傳）。
- REST 的 `modified_time` 放在 multipart 欄位會失敗（錯誤 120，`reason: type`）。放在 query string 可以成功。

## 3. 實測

### 3.1 一般上傳（v2，單一 multipart）

| 項目 | 結果 |
|---|---|
| 200 MiB 隨機資料，LAN 不限速 | 6.0 秒完成，`success: true` |
| 200 MiB，限速 5 MB/s | body 40.0 秒送完。之後 **2.8 秒**才收到回應（伺服器在 body 完成後還要處理） |
| 下載後 MD5 和本機比較 | 相同 |

### 3.2 上傳期間的其他呼叫

每 0.8 秒呼叫一次 `Files list` v2，每次開新的 TCP 連線。兩組同時進行：同一個 sid，和另一個登入的 sid。

| 情況 | 呼叫次數 | 失敗 | 最大延遲 | 平常延遲 |
|---|---|---|---|---|
| 不限速上傳（6 秒） | 各 約 50 | 0 | 0.17 秒 | 0.04–0.05 秒 |
| 限速上傳（43 秒） | 各 64 | 0 | 0.08 秒 | 0.04–0.05 秒 |

上傳期間延遲最多增加約 2–3 倍，沒有阻塞。同一條 HTTP/2 連線上的多工（multiplexing）**沒有測試**。

### 3.3 分段上傳（v2 + `SLICEUPLOAD`）

3 MiB 檔案切成 3 段，每段 1 MiB：

| 請求 | `X-FILE-CHUNK-END` | 回應 |
|---|---|---|
| 空 body 查詢 | false | `tmp_newly_created: true, uploaded_size: 0` |
| 第 1 段 | false | `tmp_newly_created: false, uploaded_size: 1048576` |
| 空 body 查詢 | false | `uploaded_size: 1048576` |
| 第 2 段 | false | `uploaded_size: 2097152` |
| 第 3 段 | true | 完整項目，`size: 3145728` |
| 同一個 `X-TMP-FILE` 再查詢 | false | `tmp_newly_created: true, uploaded_size: 0`（暫存檔已經用掉，會建立新的） |

- 下載後 MD5 和本機相同。`hash` 和一般上傳同一份內容的 `hash` 相同。
- 不先查詢、直接送第一段也可以（回應 `tmp_newly_created: true`）。
- **重送同一段會造成損壞。** 第 1 段送兩次後，`uploaded_size` 變成 2 MiB，最後檔案是 4 MiB。
- 暫存檔和 `path` 沒有綁定。最後一個請求的 `path` 決定檔案位置。

### 3.4 中斷和續傳

200 MiB 檔案，一個請求（`X-FILE-CHUNK-END: true`），限速 5 MB/s，15 秒後終止 curl：

| 時間 | 結果 |
|---|---|
| 終止後立刻查詢 | `1054 blocked by flock` |
| 之後每 2–10 秒查詢一次 | 一直是 1054（用另一個 session 查詢也一樣） |
| 終止後約 9 分 16 秒～10 分 7 秒 | 鎖解除：`uploaded_size: 76479511` |
| 登出，再重新登入新 session，查詢 | 仍是 `76479511`（暫存檔跨 session 保留） |
| 送出剩下的 133235689 bytes，`X-FILE-CHUNK-END: true` | `size: 209715200`，下載後 MD5 和本機相同 |

- `uploaded_size` 不是對齊某個大小。伺服器保留了斷線前收到的每一個 byte。
- 用 HTTP/1.1 重做一次中斷（50 MiB 檔案，5 秒後終止）：結果相同。
- 上傳請求還在進行時，對同一個 `X-TMP-FILE` 的任何請求都得到 1054。其他暫存檔和其他 API 不受影響。
- 鎖時間大約 10 分鐘，很可能是伺服器端的固定 timeout。這是推論，沒有文件。

HTTP/1.1 鎖時間：09:06:23 終止，09:16:19～09:16:24 之間解除（約 10 分 0 秒）。`uploaded_size: 24313346`。送出剩下的部分後，下載的 MD5 和本機相同。

2611.0004 的 live 測試（2026-11-09，HTTP/1.1，用 `JoinHandle::abort()` 中止）：

| 測試 | 結果 |
|---|---|
| 2611.0004 "Live temporary upload retention is observed"：64 MiB 一個請求、限速，3 秒後中止 | 中止後第一次查詢 1054；**603 秒**後解除；`uploaded_size: 14680064`（中止前收到的全部 bytes）。之後每 15 分鐘查詢一次，到解除後 120 分鐘，`uploaded_size` 一直不變（`tmp_newly_created: false`）。這是下限：查詢本身可能延長保留時間。同一個 session 閒置 15 分鐘後仍然有效 |
| 2611.0004 "Live locked upload restarts from zero"：64 MiB，每段 8 MiB，在第 3 段中途中止（約 20.8 MiB） | 第一次查詢 1054。`DriveClient` 改用新的 `tmp_id` 從頭上傳，中止後 7.9 秒完成；下載後內容相同。量測速度約 8.4 MiB/s |
| 2611.0004 "Live locked upload resumes after the lock"：同上，`restart_on_lock = false` | 第一次查詢 1054。等待後續傳，從 byte 21037056 開始（中止前收到的全部 bytes，大於已確認的 16 MiB）。從中止到完成 **621 秒**；下載和 Range 下載後半段都相同 |

所以中止後的 1054 已經觀察 5 次；鎖時間量測 4 次，都在約 9 分 16 秒～10 分 21 秒之間（2611.0004 "Live locked upload resumes after the lock" 的 621 秒包含解除後送出剩下約 43 MiB 的時間，所以是上限）。

### 3.5 `modified_time`

| 送法 | 結果 |
|---|---|
| v2，query `modified_time=1600000000` | 保留 `1600000000` |
| v2，multipart 欄位 `modified_time=1500000000` | 保留 |
| v2，`modified_time=1600000000.75` | 存成 `1600000000`（捨去小數） |
| v2，`created_time=1400000000` | 保留 |
| v2 `SLICEUPLOAD`，在最後一個請求帶 `modified_time` | 保留 |
| REST v1，query `modified_time` | 保留 |
| 不送 `modified_time` | 使用伺服器目前時間 |

`Files get` v3 讀回的值相同。

### 3.6 `hash` 欄位

`hash` **不是**內容的 MD5。例：內容 `hello\n` 的 MD5 是 `b1946ac9…`，伺服器 `hash` 是 `63481c78…`。`hash` 只和內容有關：同樣內容、不同檔名或不同 `modified_time`，`hash` 相同。演算法不明。要驗證完整性，請下載後比較，或比較同一份內容用一般上傳得到的 `hash`。（[live-probe-2026-11-09.md](live-probe-2026-11-09.md) 和 [drive-api.md](drive-api.md) 寫「`hash`（MD5）」，這個說法不正確。）

## 4. 對設計的影響

1. 使用 `Files upload` **v2** + `SLICEUPLOAD`。不要使用 v8 以上或 REST 來分段。
2. 每個檔案產生一個 32 字元 hex 的 `X-TMP-FILE`，**存到磁碟**。暫存檔跨 session 保留，所以 app 重新啟動後可以續傳。
3. 每次送資料前先查詢 `uploaded_size`，然後從那個位置送。不可以盲目重送。
4. 用固定大小的段（例如 16–64 MiB，`X-FILE-CHUNK-END: false`），最後一段用 `true`。每個請求的時間有上限，進度可以在每段之後確認。
5. 遇到 1054：這個檔案先暫停，用退避（backoff）重試查詢，最多約 10–11 分鐘。其他檔案和其他 API 可以繼續。取捨：如果已上傳的量很小，開新的 `X-TMP-FILE` 重新上傳比等 10 分鐘快；如果已上傳的量很大，就等鎖解除。舊的暫存檔會留在伺服器上（沒有刪除方法）。
6. 最後一個請求的回應可能遺失。這時查詢會得到 `tmp_newly_created: true, uploaded_size: 0`。要用 `Files get`（比較 `size` 和 `hash`）確認檔案已經完成，不要重新上傳。注意：這個查詢本身會建立一個新的空暫存檔，之後不會再用到（網頁介面也一樣）。
7. 最後一段送完後，伺服器還要處理幾秒（200 MiB 約 3 秒）。最後一段的 read timeout 要夠長。
8. 上傳和其他 API 呼叫使用不同的連線，就不會互相阻塞。
9. 用 query string 送 `modified_time`（整數秒）。

## 已驗證 / 未驗證

| 項目 | 狀態 |
|---|---|
| 網頁介面使用 `Files upload` v2 + `SLICEUPLOAD` header | ✅ 原始碼 |
| 沒有獨立的 Upload API（Drive bundle 內） | ✅ 原始碼 |
| v2 分段接上（append） | ✅ 實測 |
| 空 body 查詢回傳 `uploaded_size` | ✅ 實測 |
| v1–v7 接上，v8–v11 和 REST v1 取代 | ✅ 實測 |
| 中斷後保留已收到的 bytes，可以續傳，MD5 相同 | ✅ 實測 |
| 中斷後暫存檔被鎖約 10 分鐘 | ✅ 1054 觀察 5 次，鎖時間量測 4 次（§3.4） |
| 暫存檔跨登出和新 session 保留 | ✅ 實測 |
| 重送同一段會損壞檔案 | ✅ 實測 |
| 上傳期間其他連線的 API 呼叫不被阻塞 | ✅ 實測（LAN） |
| `modified_time`、`created_time` 被保留 | ✅ 實測 |
| `hash` 不是內容 MD5 | ✅ 實測 |
| REST 端點接受 `_sid` | ✅ 實測 |
| 鎖時間是固定值、可以設定 | ❌ 沒有驗證 |
| 暫存檔沒有完成時保留多久、何時被清除 | ⚠️ 下限：鎖解除後至少 120 分鐘（2611.0004 "Live temporary upload retention is observed"）；上限和清除時間沒有驗證 |
| 沒有完成的暫存檔能不能用 API 刪除 | ❌ 沒有找到方法 |
| 單一請求或單一檔案的大小上限 | ❌ 沒有驗證 |
| 經過 QuickConnect relay 或 WAN 的行為 | ❌ 沒有驗證 |
| 同一條 HTTP/2 連線多工時是否阻塞 | ❌ 沒有驗證 |
| `hash` 的演算法 | ❌ 不明 |

## 測試留下的東西

- 有一個 REST 測試的暫存檔（1 MiB）沒有送出最後一段，`X-TMP-FILE` 沒有保存，無法完成。它不會出現在 Drive 裡。伺服器是否會清除它，沒有驗證。

## 來源

- NAS 上的 Drive 網頁介面：`/webman/3rdparty/SynologyDrive-Drive/config`、`synodrive_common.js`（搜尋 `SYNO.SDS.Drive.Task.Upload`、`SLICEUPLOAD`、`X-TMP-FILE`、`X-FILE-CHUNK-END`、`tmp_newly_created`、`uploaded_size`、`_isResumeUploadError`、`upload_files:`）、`drive_bundle.js`、`synodrive.js`。
- DSM 共用函式庫：`/synoSDSjslib/dist/sds.bundle.js`（搜尋 `html5upload`）、`/scripts/synowebapi.js/synowebapi.min.js`（搜尋 `formData`、`createRequestConfig`）。
- REST spec：[eddyvlad/synodrive `openapi_v1.json`](https://github.com/eddyvlad/synodrive/blob/2219426/src/api/openapi_v1.json)，路徑 `/api/SynologyDrive/default/v1/files/upload`。
- 背景：`SLICEUPLOAD` 是 DSM 很早就有的「把資料接到檔案後面」機制，曾經被 CVE-2013-6955 利用（[Packet Storm 124568](https://vulners.com/packetstorm/PACKETSTORM:124568)、[FortiGuard](https://www.fortiguard.com/encyclopedia/ips/37752)）。這只說明機制存在已久，和本文的實測結果無關。
