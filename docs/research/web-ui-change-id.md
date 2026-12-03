# Drive 網頁介面改名和 `change_id`

日期：2026-11-09。環境：開發用 NAS（`HM_TEST_BASE_URL` 和網頁介面是同一台，同一個 port），Synology Drive Server 4.0.4-27894。測試帳號，沒有 2FA。

背景：開發者執行 2611.0005 "Manual web UI rename is seen" 的測試（`web_ui_rename_is_found_by_one_poll`），在網頁介面把 `My Drive/hm-test-<hex>/1/2/3/4/5/rename-me.txt` 改名為 `renamed-in-web-ui.txt`。之後 `poll_once` 回報 `requests: 3`（等於基準），沒有 `updated`，沒有 `deleted`。這和設計的 Key assumption（[2611.0001](../designs/2611.0001_macos_drive_client_architecture.md)「Key assumption」）衝突。

## 結論

- 網頁介面改名呼叫 `SYNO.SynologyDrive.Files` `update` **v2**，參數 `path="id:<file_id>"`、`name="<新名稱>"`。這和 `syno-drive` 的 `rename` **完全相同**。
- 用這個呼叫實測 3 種登入方式（`session=webui` + cookie、沒有 `session` 名稱 + cookie、`session=SynologyDrive` + `_sid`）。**3 種都立刻**讓檔案、每一層上層資料夾和 `/mydrive` 根目錄的 `change_id` 加 1。第一個樣本在呼叫後 0.3 秒。之後 120 秒內沒有再改變。
- 網頁介面的新增資料夾、上傳、移動、刪除也都是 v2，也都立刻讓根目錄的 `change_id` 增加。
- 所以**沒有重現**開發者看到的現象。API 層面沒有證據顯示網頁介面改名不會增加 `change_id`。
- 開發者那一次為什麼沒有看到變更，**原因還不知道**。2611.0005 "Manual web UI rename is seen" 的測試沒有印出根目錄的 `change_id`，也沒有確認檔案真的被改名。需要開發者執行 §5 的診斷腳本，一次就可以分辨 3 種情況。
- 根目錄沒有其他欄位可以取代 `change_id` 當錨點（§3）。

## 1. 網頁介面呼叫什麼

來源：`https://<NAS>/webman/3rdparty/SynologyDrive-Drive/` 的 `synodrive.js`、`synodrive_common.js`（2026-11-09 下載）。

| 步驟 | 檔案 | 搜尋字 | 內容（節錄） |
|---|---|---|---|
| 1. 右鍵「重新命名」 | `synodrive.js` | `renameNode:function()` | `openDriveVueWindow(SYNO.SDS.Drive.Vue.DialogRename,{…cb:function(t){SYNO.SDS.Drive.Mgr.Action.superclass.setNodeTitle.call(i,{path:SYNO.SDS.Drive.Utils.getPathId(e.id),name:t},…)` |
| 2. `setNodeTitle` | `synodrive_common.js` | `setNodeTitle:function` | `this.findAppWindow().getWebAPI().setNode({params:this.prepareParam(e),scope:this,callback:this.onCreateCallBack("setnodetitledone",t,i)})` |
| 3. `setNode` | `synodrive_common.js` | `WebAPIDesc.update_file)` | `setNode:function(e){this.appWindow.sendWebAPI(Ext.apply({params:this.copyTo({},e.params,"path,name,created_time,modified_time,labels,starred,properties,app_properties"),…},SYNO.SDS.Drive.WebAPIDesc.update_file))}` |
| 4. API 描述 | `synodrive_common.js` | `update_file:` | `update_file:{api:"SYNO.SynologyDrive.Files",method:"update",version:2}` |
| 5. `path` 的格式 | `synodrive_common.js` | `getPathId:function` | `"/"===e.charAt(0)?e:String.format("id:{0}",e)` |

另一個入口（`synodrive_common.js` 的 `renameNode:function(e,t,i,n)`）用 `{name, file_id}`，經過 `prepareRequestParams` 也變成 `path="id:<file_id>"`，最後也是 `setNodeTitle` → `update_file`。

這個請求直接送出（`sendWebAPI` 加上 API 描述），不是 `SYNO.Entry.Request` compound。`move_files` 的 `change_name` 參數（`createBgTask` 裡 `"move"===e.title&&e.params.change_name&&(e.title="rename")`）只用在移動時改名，不是改名對話框的路徑。

其他編輯動作（同一個 API 描述表，搜尋 `create_files:`、`move_files:`、`delete_files:`、`upload_files:`）：

| 動作 | 網頁介面 | `syno-drive`（`api_info.rs`） |
|---|---|---|
| 新增資料夾 | `Files create` v2 | v2 |
| 移動 | `Files move` v2 | v2 |
| 刪除 | `Files delete` v2 | v2 |
| 上傳 | `Files upload` v2（[large-upload.md](large-upload.md) §1） | v2 |
| 讀取 | `Files get` v3、`Files list` v2 | v3、v2 |

三個 bundle 裡沒有 Drive 自己的 websocket 或長輪詢。DSM 的 `synoSDSjslib/dist/sds.bundle.js` 有一個 `socket.io` 連線，但它屬於 DSM 框架，不是改名的路徑。網頁介面登入用的 `session` 名稱不在這些 bundle 裡（DSM 登入頁面負責），**沒有確認**。

## 2. 用 API 重現

方法：Python 腳本（只用標準函式庫，TLS 用 leaf 憑證 SHA-256 釘選）。一個 observer session（`SynologyDrive`）只讀取。建立 `/mydrive/hm-probe-<16 hex>/1/2/3/4/5/`，第 5 層上傳 3 個檔案。每個實驗：呼叫前讀一次，呼叫後立刻讀一次，然後每 5 秒讀一次。每次讀取 `/mydrive`、`hm-probe-<hex>`、`1`–`5`、檔案本身（`Files get` v3）。執行 2 次（第 1 次每個實驗 10 秒，第 2 次 E1/E2 各 120 秒）。兩次結束時都刪除測試資料夾（`permanent=false`），確認 My Drive 裡已經沒有它，所有 session 都已經登出。

| 實驗 | 呼叫 | 執行者的 session | 根目錄 `change_id`（第 2 次） | 何時改變 | 之後 |
|---|---|---|---|---|---|
| E1 | `Files update` v2 `{path:"id:F", name}` | `session=webui`，cookie `id=<sid>` + `X-SYNO-TOKEN` | 6153 → 6154 | 第一個樣本（0.3 秒） | 120 秒內不再改變 |
| E2 | 相同 | `session=SynologyDrive`，`_sid` | 6154 → 6155 | 0.3 秒 | 120 秒內不再改變 |
| E2b | 相同 | 沒有 `session` 名稱，cookie | 6155 → 6156 | 0.3 秒 | 30 秒內不再改變 |
| E3 | `Files create` v2 資料夾，`autorename` | `webui` | 6156 → 6158（+2） | 0.2 秒 | 不變 |
| E4 | `Files upload` v2 | `webui` | 6158 → 6159 | 0.2 秒 | 不變 |
| E5 | `Files move` v2（第 5 層 → 第 3 層），`autorename` | `webui` | 6159 → 6160 | 0.3 秒 | 不變 |
| E6 | `Files delete` v2，`permanent=false` | `webui` | 6160 → 6161 | 0.3 秒 | 不變 |

在每個實驗裡，`hm-probe-<hex>` 和 `1`–`5` 的 `change_id` 都和根目錄同時增加到相同的值（E5 移動時，來源 `4`、`5` 和目的地 `3` 都增加）。第 1 次執行的結果相同（6130 → 6131、6131 → 6132 …）。

### 2.1 每個欄位怎麼變（改名，E1/E2/E2b 相同）

| 欄位 | 檔案 | 直接上層（第 5 層） | 更上層（`1`–`4`、`hm-probe`） | `/mydrive` 根目錄 |
|---|---|---|---|---|
| `change_id` | +（等於新的全域值） | + | + | + |
| `max_id` | +（等於 `change_id`） | + | + | + |
| `sync_id` | 變成新的 `change_id` | 不變 | 不變 | 不變（固定是 2） |
| `version_id` | 變成新的 `change_id` | 不變 | 不變 | 不變（固定是 2） |
| `modified_time` | **不變** | 變成改名的時間 | 不變 | 不變 |
| `change_time` | 變成改名的時間 | 變成改名的時間 | 不變 | 不變 |

其他操作：

- 刪除（E6）和移動的來源（E5 的 `4`、`5`）：`max_id` **不變**，`change_id` 增加。和 [live-probe-2026-11-09.md](live-probe-2026-11-09.md) §1 相同。
- 新增資料夾（E3）讓 `change_id` 加 2。

### 2.2 一個意外的觀察

第 1 次執行，E1 之後 5 秒，資料夾 `2` 和 `3` 的 `modified_time` 從 `…546` 變成 `…547`，但 `change_id` 和 `change_time` 都沒有改變。`…547` 是它們的子資料夾被建立的時間。第 2 次執行沒有出現（所有資料夾都在同一秒建立）。看起來資料夾的 `modified_time` 可能**延遲更新**，而且不會增加 `change_id`。只出現 1 次，原因**沒有確認**。影響：`sync-core` 的可見欄位包括 `modified_time`，所以這種改變只有在下一次重新列出或 6 小時的完整核對時才會被看到，完整核對會把它記錄成一筆差異。

## 3. 其他欄位可以當錨點嗎

不行。只看根目錄時：

- `sync_id`、`version_id`、`modified_time`、`change_time`：根目錄的值在所有實驗裡都**沒有改變**。
- `max_id`：刪除和移動的來源不會增加。
- 只有 `change_id` 在所有 7 種操作都增加。

第 5 層的 `modified_time` 和 `change_time` 會改變，但只在直接上層，上面的層級不變，所以不能用它找到深層的變更。

## 4. 為什麼 2611.0005 "Manual web UI rename is seen" 沒有看到變更（假設，都還沒有驗證）

| 假設 | 和現有證據的關係 |
|---|---|
| (A) 改名沒有發生在測試帳號的這個檔案上（例如網頁介面用了另一個帳號、另一個 view，或改了別的檔案） | 2611.0005 "Manual web UI rename is seen" 的測試沒有用 `get` 確認檔案的名稱。`hm-test-<hex>` 只在測試帳號的 My Drive 裡，所以開發者看到它表示很可能是同一個帳號，但沒有記錄。 |
| (B) 改名發生了，但網頁介面造成的改變不會讓上層 `change_id` 增加 | 和 §2 衝突：相同的 API、相同的版本、相同的參數，3 種 session 都立刻增加。只有在網頁介面的請求有我們沒有模擬到的差異時才可能成立（例如瀏覽器 session 的其他屬性）。 |
| (C) `change_id` 增加了，但比輪詢晚 | §2 裡全部在 0.3 秒內出現，120 秒內沒有延遲的改變。開發者等了幾秒才按 Enter。 |
| (D) `change_id` 增加了，但測試的推論錯了 | 可能性很低。`Walker::changed`（`core/sync-core/src/poll/walk.rs`）在根目錄的 `change_id` 和儲存的值不同、而且根目錄已經列舉過時，一定會把根目錄放進佇列並列出它，所以請求數至少是 4。`record_enumeration(&root, …)` 會設定「已經列舉」。所以 `requests: 3` 表示 NAS 回傳的根目錄 `change_id` 等於儲存的值。2611.0005 "Deep change from another session is seen" 用相同的步驟，根目錄增加時請求數是 17。 |

所以剩下 (A) 和 (B)：改名沒有到達這個檔案，或者真的瀏覽器有我們沒有模擬到的差異。§5 的診斷可以分辨這兩種。

## 5. 開發者要執行的診斷

腳本：`scripts/web-ui-change-id-diag.py`（只用 Python 標準函式庫；TLS 用 `HM_TEST_CERT_SHA256` 釘選；不印出帳號、密碼、`sid`、`synotoken`）。

```
cd ~/workspace/hm-synology-client && python3 -I scripts/web-ui-change-id-diag.py ~/workspace/hm-synology-client/.env
```

它做的事：

1. 登入測試帳號，建立 `/mydrive/hm-diag-<16 hex>/1/2/3/4/5/rename-me.txt`。
2. **立刻開始**每 5 秒讀取檔案、每一層、`/mydrive` 的 `change_id`、`max_id`、`sync_id`、`version_id`、`modified_time`、`change_time` 和檔案名稱。
3. 印出步驟：用測試帳號登入網頁介面，打開資料夾，改名，按 Enter。
4. 按 Enter 之後再讀 180 秒。然後用一個**新的** session 讀根目錄和列出第 5 層（排除 session 快取）。
5. 印出表格（只印有改變的列，每列有時間）和結論：
   - **VERDICT R**：測試樹裡有項目在資源回收筒（`removed: true`）→ 執行中資料夾被刪除，結果不能用。
   - **VERDICT A**：檔案名稱沒有改變 → 改名沒有到達這個帳號的樹。對應 §4 (A)。
   - **VERDICT B**：檔案改名了，根目錄 `change_id` 也增加了，並印出延遲。對應 §4 (C) 或 (D)。
   - **VERDICT C**：檔案改名了，但 180 秒內根目錄 `change_id` 沒有改變 → Key assumption 對網頁介面不成立。對應 §4 (B)。
6. 刪除測試資料夾（`permanent=false`），確認已經不在 My Drive，登出所有 session。按 Ctrl-C 也會清理。

請只改名。不要打開、預覽、移動、加星號或加標籤：打開檔案時網頁介面也會呼叫 `Files update` v2（`synodrive_common.js` 的 `updateRecently`，只有 `path`），會干擾結果。

請把終端機的完整輸出貼回來，並記下網頁介面右上角顯示的帳號。不需要 cargo。

## 6. 用 sync-core 重現（2611.0005 "Automatic web API rename is seen"）

開發者執行 §5 的診斷，結果是 **VERDICT B**：真的瀏覽器改名後 1.6 秒內，根目錄 `change_id` 6175 → 6176，每一層都增加。所以 NAS 的行為符合 Key assumption。

新的 live 測試 `auto_rename_by_a_new_session_is_found_by_one_poll`（`core/sync-core/tests/live.rs`，feature `live`，DoD 指令會執行）：和 2611.0005 "Manual web UI rename is seen" 用**同一個**設定流程（`synced_tree`），然後由一個**設定之後才登入**的 session 呼叫 `Files update` v2 `path="id:<file_id>"`（網頁介面的呼叫），再由 session A 執行一次 `poll_once`。

| 執行 | 改名的 session | 設定和改名之間 | 根目錄 `change_id` | `poll_once` | 結果 |
|---|---|---|---|---|---|
| 2 次 | B（設定前登入） | 0 秒、150 秒 | 6190 → 6191、6205 → 6206 | 17 個請求，送出改名的檔案 | ✅ |
| 5 次 | C（設定後登入） | 0 秒 | 6220 → 6221 … 6280 → 6281 | 17 個請求 | ✅ |
| 5 次（DoD 指令，和 2611.0005 "Deep change from another session is seen" 一起） | C | 0 秒 | 6314 → 6315 … 6450 → 6451 | 17 個請求 | ✅ |

12 次全部成功，沒有出現 1002。`journal_added` 是 2：改名的檔案，和第 5 層資料夾（改名讓直接上層的 `modified_time` 改變，§2.1）。

### 6.1 開發者那一次 2611.0005 "Manual web UI rename is seen" 的原因

`requests: 3` 表示 session A 讀到的 My Drive 根目錄 `change_id` 和設定時儲存的值**相同**。檢查過的其他可能：

- `sync-core` 在設定和輪詢之間沒有寫入 store（測試在這段時間只讀 stdin）；`view.last_change_id` 是設定時那次輪詢寫入的。
- `syno-drive` 沒有任何快取；每次 `get` 都送出請求。
- 輪詢讀的根目錄和儲存的是同一個 `file_id`（不同時 `views_added` 會是 1）。
- 等待時間（150 秒）、改名的 session 在設定之後才登入：都重現不了。

根目錄的 `change_id` 會因為測試帳號 My Drive 裡**任何**項目的改變而增加（§2、live-probe §1），所以 `requests: 3` 證明：在設定和輪詢之間，測試帳號的 My Drive 裡**沒有任何改變**經過 Drive 服務。結論：那一次的改名沒有在輪詢之前，經過測試帳號的 Drive 服務到達這個檔案。可能的方式（沒有辦法再分辨）：網頁介面用的是另一個帳號、用 File Station 直接改檔案系統（Drive 之後才索引，這是 A2 的「NAS 本機」情況，沒有實測），或者改名在網頁介面顯示了但沒有成功。**不是** `sync-core` 或 NAS 處理網頁介面呼叫的問題。

舊的 2611.0005 "Manual web UI rename is seen" 沒有確認改名真的到達檔案，所以不能分辨這些情況。新的 2611.0005 "Manual web UI rename is seen" 和 2611.0005 "Automatic web API rename is seen" 使用同樣的檢查，依照順序：(1) 用 session B 確認檔案名稱已經改變（最多等 30 秒），否則失敗並說明「改名沒有到達測試帳號的這個檔案」；(2) 根目錄 `change_id` 增加了，否則失敗並說明「Key assumption 不成立」；(3) 一次 `poll_once` 送出改名的檔案，否則就是 `sync-core` 的錯誤。

## 已驗證 / 未驗證

| 項目 | 狀態 | 證據 |
|---|---|---|
| 網頁介面改名 = `Files update` v2，`path="id:<file_id>"`，`name` | ✅ 已驗證（靜態） | §1 的 bundle 節錄 |
| 網頁介面的新增資料夾、移動、刪除、上傳的 API 版本和 `syno-drive` 相同 | ✅ 已驗證（靜態） | §1 |
| 用這個呼叫改名，檔案、每一層、`/mydrive` 的 `change_id` 立刻增加 | ✅ 已驗證（2 次執行，3 種 session） | §2 |
| 改名後 120 秒內沒有延遲出現的第二次改變 | ✅ 已驗證（E1、E2） | §2 |
| 網頁介面風格的新增資料夾、上傳、移動、刪除也立刻增加根目錄 `change_id` | ✅ 已驗證（`webui` session） | §2 E3–E6 |
| 根目錄的 `sync_id`、`version_id`、`modified_time`、`change_time` 不會因為子項目改變而改變 | ✅ 已驗證 | §2.1、§3 |
| 網頁介面登入使用的 `session` 名稱 | ❓ 未驗證 | 不在 Drive bundle 裡 |
| 網頁介面（真的瀏覽器）改名不會增加 `change_id` | ❓ 未驗證，**沒有重現** | 只有開發者的 1 次 2611.0005 "Manual web UI rename is seen" 結果，而且是間接證據 |
| 開發者那一次的原因（§4 A/B/C/D） | ❓ 未驗證 | 需要 §5 的診斷 |
| 診斷腳本：語法檢查通過；表格和 VERDICT A/B/C/R 的邏輯用假資料離線檢查過；`scripts/check-no-trust-all.sh` 通過（腳本只檢查 `core/`；Python 腳本用 `CERT_NONE` 連線，但送出任何請求前先比對 leaf 憑證的 SHA-256，不符合就停止） | ✅ 已驗證 | 離線檢查 |
| 診斷腳本對 NAS 實際執行 | ❌ 沒有執行（需要開發者操作網頁介面） | — |
| 資料夾 `modified_time` 延遲更新而不增加 `change_id` | ⚠️ 觀察到 1 次，原因未驗證 | §2.2 |
| 不同使用者（分享）、團隊資料夾、官方 client、NAS 本機的改變 | ❓ 未驗證 | 和本文件無關，見 [live-probe-2026-11-09.md](live-probe-2026-11-09.md) §8.1 |
