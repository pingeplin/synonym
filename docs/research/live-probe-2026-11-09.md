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
