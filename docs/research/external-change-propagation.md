# Drive 服務以外的變更（File Station）和 `change_id`

日期：2026-11-09。環境：開發用 NAS，Synology Drive Server 4.0（`SYNO.SynologyDrive.Files` v1–11）。測試帳號，沒有 2FA。

背景：開發者在 DSM **File Station** 把 Drive 測試資料夾裡的一個檔案改名。148 秒後，My Drive 根目錄的 `change_id` 沒有改變。假設是：Drive 服務以外的變更（File Station、SMB/AFP、rsync、NAS 本機）要等 Drive Server 重新索引才會出現，延遲不知道，或者一直不出現。

## 結論

- **假設不成立（在這個 NAS 和這個帳號上）。** 用 File Station API 做的 15 個操作，**全部在 5–7 秒內**出現在 Drive 裡。檔案、每一層上層資料夾、`/mydrive` 根目錄的 `change_id` 一起增加，和 Drive API 的變更相同。
- 延遲來自 Drive 的索引，不是來自我們的讀取。沒有任何 Drive 讀取的 60 秒裡，Drive 仍然在操作後約 5.5 秒記錄了變更（§3.3）。所以**不需要觸發**。
- 對輪詢的影響：只依靠 `change_id` 的輪詢器**可以**看到 File Station 的變更，只是晚約 6 秒。在操作後 6 秒內執行的輪詢看不到它，下一次輪詢會看到。輪詢器不需要改。
- 開發者那一次為什麼 148 秒內沒有變化，**原因還不知道**，這次沒有重現（§5）。

## 1. My Drive 在檔案系統的位置

| 項目 | 結果 |
|---|---|
| `SYNO.FileStation.List` `list_share` | 2 個共用資料夾：`/home`（`real_path` = `/volume1/homes/<帳號>`）和 `/video` |
| My Drive 的位置 | **就是 home 的根目錄**。`/mydrive/hm-fsprobe-<hex>` = File Station 的 `/home/hm-fsprobe-<hex>` = `/volume1/homes/<帳號>/hm-fsprobe-<hex>`。不是 `/home/Drive`。 |
| `Files get` v3 的 `dsm_path` | 所有項目（根目錄、資料夾、檔案）都是空字串。不能用它找到路徑。 |
| `Files get` v3 的 `path` | 相對 My Drive 根目錄的路徑（例如 `/hm-fsprobe-<hex>/1/2/3/rename-me.txt`）。在這個帳號上，`/home` + `path` = File Station 路徑。 |
| 測試帳號可以用 File Station API 嗎 | 可以。`session=SynologyDrive` 登入得到的 `sid` 可以直接呼叫 `SYNO.FileStation.*`。 |
| `SYNO.API.Info` 的版本 | `Rename` v1–2、`CopyMove` v1–3、`Upload` v2–3、`Delete` v1–2、`CreateFolder` v1–2、`List` v1–2，都在 `entry.cgi` |

## 2. 方法

- Python 腳本（只用標準函式庫）。TLS 用 `HM_TEST_CERT_SHA256` 釘選 leaf 憑證，每個連線先檢查再送出請求。不印出帳號、密碼、`sid`、`synotoken`、`did`。
- 用 Drive API 建立 `/mydrive/hm-fsprobe-45c02d638f10559d/1/2/3/rename-me.txt` 和 `sibling.txt`。
- 每個操作：先讀基準，再用 File Station API 做**一個**操作，然後用 Drive API 取樣。
- 取樣只用 `Files get` v3 `path="id:<file_id>"`（資料庫讀取），讀根目錄、`hm-fsprobe-<hex>`、`1`、`2`、`3`、檔案、`sibling.txt`。操作 A 每 10 秒一次，之後的操作前 60 秒每 1 秒一次，之後每 10 秒一次，最多 15 分鐘。取樣時**不用** `list`，也不用一般路徑的 `get`，避免取樣本身變成觸發。
- 判斷「出現」：`hm-fsprobe-<hex>` 的 `change_id` 改變，而且項目本身反映了操作（名稱、`parent_id`、`removed`）。只看根目錄不夠，因為同一個帳號可能有其他測試在執行。
- 出現之後，用 `Files list` v2 列出相關的上層一次來確認。
- 結束時用 Drive API 刪除測試資料夾（`permanent=false`），確認 `list /mydrive` 和 File Station 的 `/home` 都沒有它。所有 session 都已經登出。

## 3. 結果

### 3.1 每種操作的延遲

「出現」是第一個看到變更的樣本，距離 File Station 呼叫回應的時間。「Drive 記錄時間」是項目的 `change_time`（整數秒）減去呼叫開始的時間，誤差約 ±1 秒。

| # | File Station 操作 | 出現 | Drive 記錄時間 | 根目錄 `change_id` | 其他 |
|---|---|---|---|---|---|
| A | `Rename` v2 檔案（第 3 層） | ≤ 10 秒（第一個樣本） | 6.4 秒 | 6496 → 6497 | `file_id` 不變；檔案 `modified_time` 不變；第 3 層 `modified_time` 改變 |
| B | `Upload` v2 新檔案到第 3 層 | 5.0–6.0 秒 | — | 6497 → 6498 | `list` 第 3 層有 `new-by-fs.txt` |
| C | `CopyMove` v3 `remove_src=true`，`sibling.txt` 第 3 層 → 第 1 層 | 6.0 秒 | 5.8 秒 | 6498 → 6499 | `file_id` 不變，`parent_id` 變成第 1 層；來源和目的地每一層都增加；第 3 層 `max_id` 不變 |
| D | `Delete` v2 檔案 | 6.0 秒 | — | 6499 → 6500 | `get id:` 回傳 `removed: true`，和 Drive API 刪除後相同（[live-probe-2026-11-09.md](live-probe-2026-11-09.md) §7.3(c)）；`list` 第 3 層沒有它；`max_id` 不變 |
| V1–V5 | `Rename` v2 同一個檔案 5 次 | 6.8、5.7、5.6、5.7、5.7 秒 | 5.6、4.7、4.8、5.0、5.2 秒 | 每次 +1 | `file_id` 不變 |
| V6 | `Rename` v2，用 `session=FileStation` 登入 | 5.7 秒 | 5.3 秒 | +1 | 和 `SynologyDrive` session 相同 |
| V7 | `Rename` v2，之後 60 秒**完全不讀 Drive** | 60.1 秒（第一次讀取） | **5.5 秒** | +1 | 見 §3.3 |
| V8 | `Rename` v2，第 6 層的檔案 | 5.7 秒 | 5.2 秒 | +1 | 深度沒有影響 |
| V9 | `Rename` v2，第 5 層的**資料夾** | 6.7 秒 | 5.3 秒 | +1 | 出現之後，子檔案的 `path` 已經是新的資料夾名稱（`…/4/5r/6/deep-renamed.txt`） |
| V10 | `Upload` v2 `overwrite=true`（改內容） | 6.3 秒 | — | +1 | `file_id` 不變；`hash`、`size`、`modified_time`、`version_id` 改變；見 §3.4 |
| V11 | `CreateFolder` v2 | 6.3 秒 | — | +1 | `list` 第 1 層有 `fs-folder` |

15 個操作全部在 15 分鐘內出現，最慢 6.8 秒（A 是 10 秒取樣的上限）。

### 3.2 每一層的 `change_id`

和 Drive API 的變更相同（[live-probe-2026-11-09.md](live-probe-2026-11-09.md) §1）：

- 項目、每一層上層、`hm-fsprobe-<hex>`、`/mydrive` 根目錄的 `change_id` 增加到同一個新值。
- 移動時，來源（第 2、3 層）和目的地（第 1 層）都增加。
- 刪除和移動的來源，`max_id` 不增加。

### 3.3 不需要觸發

V7 在 File Station 改名後 60 秒內沒有任何 Drive API 讀取。之後第一次讀取時，變更已經在那裡，而且檔案的 `change_time` 是呼叫後 5.5 秒。所以 Drive 自己在約 5 秒內索引了這個變更，不是因為我們讀取。所有操作都在 15 分鐘內出現，所以沒有執行第 4 項的觸發測試（Drive `list`、一般路徑的 `get`、File Station `list`、Drive 寫入）。

### 3.4 外部改內容的其他觀察

V10（File Station 覆蓋檔案內容）：

- `revisions` **沒有增加**（8 → 8）。Drive API 用 `conflict_action=version` 上傳時會增加。外部改內容可能不會留下舊版本。只測試 1 次。
- 檔案的 `change_time` **沒有改變**（它還是上一次改名的時間）。所以不能用 `change_time` 判斷內容變更。`change_id`、`hash`、`version_id`、`modified_time` 都有改變。

## 4. Drive 端的設定（只讀）

用 Drive 網頁介面的 API 描述（`synodrive_common.js` 的 `get_setting`、`info`、`get_quota`、`get_db_config`、`get_dsm_setting`、`get_user_setting`）呼叫，參數空白：

| API | 結果 |
|---|---|
| `SYNO.SynologyDrive.Settings` `list` v2 | 錯誤 101 |
| `SYNO.SynologyDrive.Info` `get` v2、`quota` v2 | 錯誤 101 |
| `SYNO.SynologyDrive.Config` `get` v1 | 錯誤 101 |
| `SYNO.SynologyDrive.DSM` `get` v1 | 錯誤 101 |
| `SYNO.SynologyDrive.Users` `get` v1 | 錯誤 101 |
| `SYNO.FileStation.Info` `get` v1、v2 | 錯誤 101 |

`SYNO.SynologyDrive.Index` 在 `SYNO.API.Info` 裡（v1），但網頁介面的 JS 沒有用它，也沒有 `reindex`、`rescan` 等字。沒有呼叫任何會改變 NAS 狀態的方法。結論：用測試帳號**沒有讀到**和「索引外部變更」有關的設定。101 的原因（缺少參數，或只有管理員可以用）沒有確認。

## 5. 開發者那一次為什麼沒有變化（假設，都還沒有驗證）

這次 15 個 File Station 操作全部在 7 秒內出現，所以「File Station 的變更要很久才被索引」**沒有被證實**。可能的原因：

| 假設 | 說明 |
|---|---|
| (A) DSM File Station 用了另一個帳號（例如管理員，從 `/homes/<測試帳號>/…` 改名），或改了別的資料夾 | 這次只測試了測試帳號自己的 File Station API。管理員帳號沒有測試。 |
| (B) 索引當時很忙，排隊延遲 | 同一個帳號可能有其他 live 測試同時執行。這次沒有看到延遲，但負載高的情況沒有測試。 |
| (C) 改名在 UI 顯示了，但沒有成功；或根目錄的 `change_id` 是在改名之前讀的 | 沒有記錄。 |
| (D) SMB/AFP、rsync、NAS 本機 shell 的變更和 File Station 不同 | 沒有測試。File Station 寫入檔案系統的方式和它們可能不同。 |

建議：下一次開發者用 DSM File Station UI 改名時，記錄登入的帳號、File Station 顯示的完整路徑、改名的時間，並在改名後 10 秒內用 `web-ui-change-id.md` §5 的診斷腳本（目前在 branch `worktree-agent-a0088c268fbb4e4e2`）（或同樣的取樣方式）讀取根目錄和檔案。

## 6. 已驗證 / 未驗證

| 項目 | 狀態 | 依據 |
|---|---|---|
| 測試帳號的 My Drive = File Station `/home` = `/volume1/homes/<帳號>` | 已驗證 | §1，`list_share` 的 `real_path` 和新資料夾的位置 |
| `dsm_path` 是空字串 | 已驗證 | §1 |
| 測試帳號可以用 File Station API（Drive session 的 `sid`） | 已驗證 | §1、§3 |
| File Station 改名、上傳、移動、刪除、覆蓋、新增資料夾都讓每一層和根目錄的 `change_id` 增加 | 已驗證 | §3.1，15 個操作 |
| 延遲約 5–7 秒 | 已驗證 | §3.1 |
| 延遲和 Drive 讀取無關（不需要觸發） | 已驗證（1 次） | §3.3（V7） |
| File Station 改名和移動不改變 `file_id` | 已驗證 | §3.1 A、C、V1–V9 |
| File Station 刪除後，`get id:` 回傳 `removed: true` | 已驗證 | §3.1 D |
| File Station 刪除的檔案在磁碟上到哪裡（`#recycle` 或直接刪除） | 未驗證 | 沒有檢查 |
| 外部覆蓋內容不增加 `revisions`，不改變 `change_time` | 已驗證（1 次） | §3.4 |
| 用測試帳號可以讀 Drive 的索引設定 | 未驗證（全部回傳 101） | §4 |
| SMB/AFP、rsync、NAS 本機 shell 的變更有相同的行為 | 未驗證 | 沒有測試 |
| 管理員帳號從 `/homes/<帳號>` 改名有相同的行為 | 未驗證 | 沒有測試 |
| 高負載時的延遲 | 未驗證 | 沒有測試 |
| 開發者那一次 148 秒沒有變化的原因 | 未驗證 | §5 |
