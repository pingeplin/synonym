# macOS File Provider + Rust 調查

日期：2026-11-09。檢查環境：macOS 26.7.2、Xcode 27.2、XcodeGen 2.46.0、rustc 1.99.1。

## 建議的專案結構

```
project.yml              XcodeGen spec
core/                    Rust workspace：連線、Drive API、同步狀態、UniFFI 介面
                           → staticlib + 產生的 Swift → Frameworks/Core.xcframework (arm64)
App/                     SwiftUI 主程式：登入、NSFileProviderManager.add、設定
Extension/               .appex：很薄的 Swift NSFileProviderReplicatedExtension，呼叫 Rust
Shared/                  Swift 共用型別、app group 路徑
```

- 兩個 target 都需要：`app-sandbox`、`application-groups`（`<TEAMID>.<name>`）。Extension 另外需要 `network.client`。Filen 上線的設定相同 [6]。
- Extension 的 Info.plist：`NSExtensionPointIdentifier = com.apple.fileprovider-nonui`、`NSExtensionPrincipalClass`、`NSExtensionFileProviderDocumentGroup` [6][3]。
- 主程式呼叫 `NSFileProviderManager.add(NSFileProviderDomain(...))`。沒有 domain，Finder 裡就看不到任何東西 [1]。

## 重點

1. **Extension 要用 Swift 寫一層薄外殼。** 系統用 `NSExtensionPrincipalClass` 指定的 ObjC 類別載入 extension。`objc2-file-provider` 有 Rust binding [12]，但目前找到的實際專案都用 Swift/ObjC 外殼。
2. **簽章。** App groups、App Sandbox、Hardened runtime、Keychain sharing 不需要付費 [4]。FileProvider Testing Mode 和 Push notifications 需要付費 [4]。開發者的 team 是付費會員，而且資格有效（2026-11-09 確認）。
3. **必要的方法。** `init(domain:)`、`invalidate`、`item(for:)`、`fetchContents`、`createItem`、`modifyItem`、`deleteItem`、`enumerator(for:)` [2]。Enumerator 要實作 `enumerateItems`；working set enumerator 還要實作 `enumerateChanges` 和 `currentSyncAnchor`。錨點太舊時回傳 `.syncAnchorExpired`，系統會重新同步 [1]。每個方法都回傳 `Progress`，而且必須呼叫 completion handler。
4. **沒有遠端變更 feed 時**：自己輪詢，然後呼叫 `signalEnumerator`。Apple 把輪詢列為有效的來源 [1]。Apple 建議先 signal 改變的容器，再 signal `.workingSet` [3]；但 Nextcloud 的開發者表示，單一資料夾的 signal「通常被忽略」[10]，所以要依靠 `.workingSet`。
5. **每個 domain 會在自己的 extension process 裡執行。** 存放快照的資料庫必須允許多個 process 同時存取 [10][13]。
6. **橋接：UniFFI。** Rust 的 async 函式會變成 Swift 的 `async`（`#[uniffi::export(async_runtime = "tokio")]`）[11][16]。限制：沒有內建的方法可以取消 future [11]，所以 `Progress` 的取消要呼叫 Rust 提供的取消 handle。使用 UniFFI 的上線產品：Firefox iOS [17]、Element X [18]、Bitwarden [19]、Filen File Provider [6]。swift-bridge 還在 0.1.x [20]。
7. **tokio + reqwest/rustls 可以在 sandbox 的 extension 裡執行。** Filen 就是這樣做 [6]。
8. **帳號資料共用。** Data-protection keychain 的 access group 需要 provisioning profile 授權 [14]。Filen 改用 XPC 從主程式取得 session [6]。
9. **區網權限。** macOS 15 以上連區網會跳出 Local Network 權限提示。Extension 共用主程式的權限。`NSLocalNetworkUsageDescription` 要放在主程式的 Info.plist。簽章必須用 Apple 發的憑證，不能用 ad-hoc [13]。
10. **可以只用命令列建置。** XcodeGen 支援 `app-extension` target、entitlements、`preBuildScripts`（執行 cargo）[21]。用 `xcodebuild -scheme App -allowProvisioningUpdates DEVELOPMENT_TEAM=<team> build` 建置。
11. **除錯。** `fileproviderctl`（macOS 26 上只有 `dump`、`diagnose`、`evaluate`、`check|repair`、`obfuscate`）；log：`/usr/bin/log stream --predicate 'subsystem == "com.apple.FileProvider"'`（zsh 裡 `log` 是內建指令，要用完整路徑）；`pluginkit -m -p com.apple.fileprovider-nonui`；重設 domain 要從主程式呼叫 `NSFileProviderManager.remove` / `removeAllDomains()`。
12. **FSKit 不適合。** 它是使用者空間的 volume，沒有佔位檔或「開啟時才下載」的模型，也沒有 Finder 同步狀態 [23]。

## 注意事項

開發用的 Mac 上已經安裝官方 Synology Drive Client，它也註冊了一個 File Provider extension（`com.synology.CloudStationUI.FileProvider`）。開發時要避免兩者同步同一個 Drive 空間。

## 已驗證 / 未驗證

| 項目 | 狀態 |
|---|---|
| 能力表、app group 規則、必要方法 | ✅ Apple 文件 |
| 輪詢 + `signalEnumerator` | ✅ Apple 文件 |
| Rust/UniFFI/tokio/reqwest/rustls 在 sandbox extension 裡執行 | ✅ Filen 上線產品 |
| UniFFI async 和取消的限制 | ✅ UniFFI 文件 |
| `fileproviderctl` 指令和 log subsystem | ✅ 在開發用 Mac 上檢查 |
| 系統會不會載入用付費 team 簽章的 extension | ✅ 會（app 在 `~/Applications`、使用者啟用 domain 以後）。2611.0002 的 e2e 情境全部通過過一次以上。見下面「Spike 2611.0002 實測紀錄」 |
| Keychain access group 在 app 和 extension 之間共用 | ✅ HostApp 寫入的 nonce，extension 讀到完全相同的值（2611.0002 "Extension reads the shared keychain item"、2611.0002 "Repeated setup and teardown stay clean"） |
| UniFFI async（`async_runtime = "tokio"`）在 Rust 端可以用 | ✅ 在開發用 Mac 上實測（`cargo test -p hm-ffi`，見 A6；這個 crate 在 2026-11-09 改名為 `syn-ffi`） |
| UniFFI 0.32.2 的 `uniffi-bindgen-swift` 可以從 staticlib（`.a`）產生 Swift binding、header、modulemap | ✅ 在開發用 Mac 上實測 |
| Extension 透過 UniFFI 呼叫 Rust async 函式 | ✅ `diagnostics/rust.txt` 等於 `shasum -a 256` 的結果（2611.0002 "Rust async bridge returns the digest"、2611.0002 "Missing keychain item reads as MISSING"） |
| App 是否必須放在 `/Applications` | ✅ **不需要 `/Applications`，但不可以在隱藏資料夾裡。** App 在 `.claude/worktrees/…` 時，「系統設定」的 File Providers 清單不列出它；放在 `~/Applications`（不需要管理者權限）可以 |
| 第一次註冊 domain 時是否需要手動啟用 | ✅ **需要**（macOS 26.7.2）。啟用一次以後，`--teardown` + `--setup`、以及重新安裝 app，都不會改回停用 |
| 純 Rust 的 `.appex` | ❌ 沒有實際例子 |

## Spike 2611.0002 實測紀錄（2026-11-09）

環境：macOS 26.7.2（25G332）、Xcode 27.2（27B52）、XcodeGen 2.46.0、rustc/cargo 1.99.1、UniFFI 0.32.2。Rust 原本來自 Homebrew 的 `rust`；15:44 左右，開發用 Mac 上的 Rust 改成 Homebrew 的 `rustup`（keg-only，`/opt/homebrew/opt/rustup/bin`）。這個改變不是 spike 做的，是觀察到的。所以 `build-core.sh` 的 PATH 也包含這個位置；在互動 shell 裡執行 `cargo test` 時，也要把它加進 PATH。

### 簽章：開發用的 Mac 必須註冊成 team 的裝置

只用 `-allowProvisioningUpdates` 時，每個 target 都失敗：

```
error: Device "<device>" isn't registered in your developer account. The device must be registered in order to be included in a provisioning profile. (in target 'HostApp' from project 'HostApp')
error: No profiles for 'com.eplin.hmsynology' were found: Xcode couldn't find any Mac App Development provisioning profiles matching 'com.eplin.hmsynology'. (in target 'HostApp' from project 'HostApp')
```

專案負責人同意後，`e2e.sh` 加上 `-allowProvisioningDeviceRegistration`。第一次建置失敗一次（`Build input file cannot be found: '…/Provisioning Profiles/ea774181-….provisionprofile'`，profile 還沒有寫入磁碟），第二次以後都成功。

### LaunchServices 的舊紀錄會讓 `NSFileProviderManager` 失敗

一個已經刪除、但還在 LaunchServices 裡的建置（Xcode 建置時會註冊產品）讓 `NSFileProviderManager.domains()` 失敗：`Code=-2001 "The application cannot be used right now."`，underlying `-2014`；`fileproviderd`：`could not resolve URL while initializing a bundle record!`。用 `lsregister -u <舊路徑>` 移除後恢復。所以 `e2e.sh` 安裝 app 以後，對建置位置執行 `lsregister -u`。

### 手動啟用和 app 位置

- 第一次註冊時，`fileproviderctl dump com.eplin.hmsynology.fileprovider/spike` 顯示 `(⏹  user-disabled)`；`fileproviderd` 的每個工作都失敗：`FP -2011 "Sync is not enabled"`（`NSFileProviderError.domainDisabled`）；domain 裡的任何路徑都回傳 `Operation timed out`；extension process 沒有啟動。
- App 在 `.claude/worktrees/…`（隱藏資料夾）時，「系統設定 > 一般 > 登入項目與延伸功能 > File Providers」不列出 extension。專案負責人把 app 複製到 `~/Applications/HostApp.app`（`ditto`、`lsregister -u` 舊路徑、`lsregister -f` 新路徑），重新註冊 domain 以後，清單出現它，啟用以後 dump 顯示 `enabled: yes`。
- 啟用狀態**會保留**：`--teardown` 再 `--setup-no-secret` 以後，dump 仍然是 `enabled: yes`；e2e 每次重新安裝 app（`rm -rf` + `ditto`）以後，2611.0002 "System loads extension and domain appears" 也沒有出現 `user-disabled`。
- `e2e.sh` 現在把 app 安裝到 `~/Applications/Synonym.app`（2026-11-09 改名以前是 `~/Applications/HostApp.app`），結束時 app 留在那裡。

### Extension 的兩個錯誤（已修正）

1. **根項目沒有檔名。** 啟用以後 `ls` domain 資料夾仍然是 `fts_read: Operation timed out`。Extension 的 log：`[CRIT] Provider com.eplin.hmsynology.fileprovider returned invalid item … with identifier NSFileProviderRootContainerItemIdentifier, missing filename. Break on __FILEPROVIDER_BAD_ITEM_MISSING_FILENAME__`，然後 process 以 `SIGABRT` 結束，系統不斷重新啟動它。修正：`StaticTree(rootName:files:)`，根項目的名稱是 domain display name；`SharedTests` 檢查它不是空的。
2. **A10：`documentSize = nil` 讀到 0 bytes。** 佔位檔顯示 `uchg,compressed,dataless 0`；`cat` 以後旗標變成 `uchg`，但大小仍然是 0，內容是空的（`keychain.txt`、`rust.txt` 都一樣）。`fetchContents` 回傳的項目宣告了實際長度，也沒有用。修正：`item(for:)` 和列舉時先計算內容，宣告實際長度（`FileProviderItem.make`）。之後 `ls -lO` 顯示 32 和 64 bytes，`cat` 讀到完整內容。

### Domain 資料夾名稱（A1）

- 實際名稱是 `HostApp-HMSpike`：display name `HM Spike` 的空白被移除。
- HostApp 和 extension 的 `CFBundleDisplayName` 改成 `HM Spike` 以後，名稱**仍然**是 `HostApp-HMSpike`。所以字首不是 `CFBundleDisplayName`（推測是 `CFBundleName` 或執行檔名稱，沒有確認）。
- HostApp 現在用 `getUserVisibleURL(for: .rootContainer)` 取得路徑，寫入 group container 的 `domain-path.txt`；`e2e.sh` 用這個路徑，不再用名稱規則。

### 改名為 Synonym（2026-11-09）

專案改名為 Synonym（見設計文件的「開發者已經確認的決定」）。這份文件裡的舊識別碼（`com.eplin.hmsynology*`、`HostApp.app`、`HM Spike`、`HostApp-HMSpike`）是改名以前的實測紀錄，不修改。

| 項目 | 改名以前 | 現在 |
|---|---|---|
| Host app bundle id | `com.eplin.hmsynology` | `tech.radiw.synonym` |
| Extension bundle id | `com.eplin.hmsynology.fileprovider` | `tech.radiw.synonym.fileprovider` |
| App group | `5Q458ND242.com.eplin.hmsynology` | `5Q458ND242.tech.radiw.synonym` |
| Keychain access group | `5Q458ND242.com.eplin.hmsynology.shared` | `5Q458ND242.tech.radiw.synonym.shared` |
| 安裝位置 | `~/Applications/HostApp.app` | `~/Applications/Synonym.app` |
| `CFBundleDisplayName` | `HM Spike` | `Synonym` |
| Domain display name | `HM Spike` | `Synonym Spike` |
| Rust FFI crate、xcframework | `hm-ffi`、`HMCore.xcframework` | `syn-ffi`、`SynCore.xcframework` |

- 移除舊的 app：`fileproviderctl dump com.eplin.hmsynology.fileprovider/spike` 沒有 `domain:` 行（沒有註冊的 domain），所以不需要舊 app 的 `--teardown`。確認 `CFBundleIdentifier` 是 `com.eplin.hmsynology` 以後，執行 `lsregister -u`，然後刪除 `~/Applications/HostApp.app`。之後 `pluginkit -m -p com.apple.fileprovider-nonui` 不再列出 `com.eplin.hmsynology.fileprovider`。
- 新的 bundle id 是新的 extension，所以使用者要在「系統設定」再啟用一次（見「手動啟用和 app 位置」）。2026-11-09 實測：改名以後第一次 e2e 在 2611.0002 "System loads extension and domain appears" 得到 `user-disabled`；專案負責人啟用 `Synonym` 以後，第二次 e2e 的 2611.0002 的 e2e 情境全部通過，2611.0002 "System loads extension and domain appears"、2611.0002 "Repeated setup and teardown stay clean"、2611.0002 "Missing keychain item reads as MISSING" 的註冊都沒有重試（`retries=0`）。
- **新的 domain 資料夾名稱（實測）：** `~/Library/CloudStorage/Synonym-SynonymSpike`（來自 `getUserVisibleURL`，e2e 的 `NOTE System loads extension and domain appears: domain folder`）。Domain display name `Synonym Spike` 的空白被移除，和改名以前的 `HostApp-HMSpike` 規則相同。現在 `CFBundleName`、執行檔名稱和 `CFBundleDisplayName` 都是 `Synonym`，所以這次實測仍然不能分辨字首來自哪一個。
- `e2e.sh` 的殘留資料夾檢查用字首 `Synonym-`。

### Domain 出現以後，要等一下才能讀取

資料夾在 `add` 以後 0 秒就存在，但前 0–3 秒內 `ls`、`cat` 立刻回傳 `Operation timed out`（不是等 30 秒）。`e2e.sh` 的「domain 出現」改成：路徑是資料夾，而且 `ls` 可以列出它（仍然在 30 秒內）。穩定狀態下的 11 次測量（5 次量到 `cat` 成功、6 次量到 `ls` 成功）：0–3 秒。

### 重新安裝 app 以後的 extension 重新載入

- 每次 HostApp 啟動、或重新安裝 app 以後的一段時間內，`fileproviderd` 會 `Loading com.eplin.hmsynology.fileprovider`，取消正在進行的 extension 請求，並且失敗：`Failed to create extensionProcess … The connection to service with pid 78144 named (null) was invalidated`（pid 78144 是 `extensionkitservice`）、`Couldn't communicate with a helper application`。LaunchServices 每次都送出 `com.apple.LaunchServices.applicationRegistered`（`com.eplin.hmsynology`）。
- 這段時間內會發生：
  - `--setup` 失敗：`ERROR setup … Code=-2001 "No valid file provider found with identifier ‘com.eplin.hmsynology.fileprovider/spike’." … underlying Code=-2013`。
  - Domain 資料夾存在，但 30 秒（另一次測量是 90 秒）內都無法列出；之後 `--teardown` 回傳 `OK teardown`，但資料夾 90 秒內沒有消失（這一次違反 A5）。
- 穩定以後就不會發生：一次在 15:33 安裝的 app，重新載入一直持續到 15:39；之後 6 次 setup/讀取/teardown 循環都成功，`Loading` 次數是 0。重新安裝以後立刻測量：4 次啟動只有 1 次 `Loading`；但完整的 e2e（建置 + 安裝）每次有 4–9 次 `Loading`。
- 連續 3 次 e2e（每次都重新建置和安裝）：第 1 次 2611.0002 "System loads extension and domain appears" `--setup` 失敗（-2001/-2013），第 2 次 2611.0002 的 e2e 情境全部通過，第 3 次 2611.0002 "System loads extension and domain appears" `was not listable within 30s`。
- 沒有註冊 domain 時：只執行 `xcodebuild build`（LaunchServices 因此有兩筆紀錄：`~/Applications` 和建置位置），30 秒內 `Loading` 是 0 次；再對建置位置執行 `lsregister -u`，30 秒內也是 0 次。所以沒有確認是哪一個步驟觸發重新載入（`Loading` 可能只在 domain 存在時才發生）。
- 結論：每次重新安裝 app 以後，macOS 需要一段時間才穩定（觀察到的範圍：幾秒到約 6 分鐘）。
- **處理方式（專案負責人決定）：有上限的重試。** `e2e.sh` 註冊 domain 時（2611.0002 "System loads extension and domain appears"，以及 2611.0002 "Repeated setup and teardown stay clean"、2611.0002 "Missing keychain item reads as MISSING" 在 teardown 以後），遇到 `-2001`/`-2013` 或資料夾無法列出，就先 `--teardown` 移除殘留，再重新 `--setup`，總時間上限 120 秒，並印出重試次數和等待時間。
- 移除 domain 也受影響（重試只用在註冊）：
  - 第一批 5 次 e2e 裡，有 2 次 2611.0002 "Missing keychain item reads as MISSING" 的 `--teardown` 回傳 `OK teardown`，但資料夾 30 秒後仍然存在（A5）。
  - 第二批 5 次 e2e 全部通過（註冊重試 3 次，各等 31–33 秒），但最後一次結束時的 `--teardown` 回傳 `OK teardown` 以後，`fileproviderctl dump …/spike` 仍然顯示這個 domain，`HostApp-HMSpike`（含已經下載的內容）也留著。再執行一次 `--teardown` 時，HostApp 已經找不到 domain，但資料夾超過 60 秒都沒有消失。執行 `--setup-no-secret` 再 `--teardown` 以後，資料夾 5 秒內消失。
  - 第三批 5 次 e2e（加上結束時的檢查）：只有第 5 次通過。第 1 次結束時資料夾 30 秒後仍然存在；第 2、3 次 2611.0002 "Repeated setup and teardown stay clean" 的 `--teardown` 以後、第 4 次 2611.0002 "Missing keychain item reads as MISSING" 的 `--teardown` 以後，資料夾 120 秒後仍然存在。註冊重試在第 1 次用了 1 次（2611.0002 "System loads extension and domain appears"，33 秒）和 2 次（2611.0002 "Missing keychain item reads as MISSING"，34 秒）。
  - 16:17:17 系統的 `fileproviderd` 重新啟動（pid 678 → 35790，launchd：`Successfully spawned fileproviderd[35790] because ipc (mach)`；使用者的 DiagnosticReports 沒有 `fileproviderd` 的 crash report）。這是所有 File Provider（包括官方 Synology Drive 和 OneDrive）共用的 daemon。重新啟動以後，帶有已下載內容的 domain 在移除時常常卡住。原因沒有確認。
  - **處理方式（專案負責人決定）：確認和恢復。** e2e 開始時、2611.0002 "Repeated setup and teardown stay clean"、2611.0002 "Missing keychain item reads as MISSING" 和結束時的 `--teardown` 以後，最多等 120 秒，直到 domain 不在 `fileproviderctl dump` 裡、而且資料夾消失；否則執行 `--setup-no-secret` 再 `--teardown`，最多 2 次，然後失敗並印出證據。每次印出 `NOTE <情境> removal: recoveries=N waited=Ts`。
  - 最後的驗收執行（2026-11-09，1 次）：2611.0002 的 e2e 情境和結束時的確認全部通過。2611.0002 "Repeated setup and teardown stay clean" 的移除用了 2 次恢復、244 秒；結束時的移除用了 1 次恢復、121 秒；其他註冊和移除都沒有重試（0–2 秒）。之後官方的 `SynologyDrive-my-drive`、`SynologyDrive-video`、`OneDrive-Personal` 都可以列出。
  - 加上 `keychain=absent` 檢查以後再執行 1 次：2611.0002 的 e2e 情境和結束時的確認全部通過；2611.0002 "System loads extension and domain appears" 註冊重試 1 次（32 秒），每次移除都沒有恢復（1 秒）；每次 `--teardown` 都回傳 `OK teardown keychain=absent`。官方的三個 domain 仍然可以列出。
  - 驗收標準改成 1 次完整、乾淨的執行，不再連續執行多次，避免讓共用的 `fileproviderd` 承受壓力。
- **對正式產品的影響：** app 更新以後也會有同樣的重新載入期間。正式的 HostApp 註冊 domain 時必須重試（遇到 `-2001`/`-2013`、或 domain 還不能使用時），不能假設第一次 `add` 就成功。

### 其他實測項目

- **A6：✅ 成立。** 在 `#[tokio::test]` 裡 `digest("abc")` 回傳 SHA-256 公開測試向量；用 `futures_executor::block_on` 直接呼叫時 panic，訊息是 `there is no reactor running, must be called from the context of a Tokio 1.x runtime`。UniFFI 產生的 Swift 函式是 `public func digest(input: String) async -> String`。
- **建置順序：** `Frameworks/SynCore.xcframework`（2026-11-09 改名以前是 `HMCore.xcframework`）不存在時，Xcode 在 `CreateBuildDescription` 階段就失敗（`There is no XCFramework found at ...`），`preBuildScripts` 還沒有執行。所以 `e2e.sh` 在 `xcodegen generate` 之前先執行 `scripts/build-core.sh`。同一個 DerivedData 會記住這個失敗，所以 `e2e.sh` 每次都刪除 `build/`。
- **Deployment target 26.0：** Rust 標準函式庫是為 macOS 26.0 編譯的；deployment target 15.0 時，連結器對每個 std 物件檔發出警告。
- **`uniffi-bindgen-swift --xcframework`** 產生 `framework module`，不適合 `-library` + `-headers` 的 xcframework，所以不使用。
- **`pipefail` 和 `grep -q`：** `codesign -dv … | grep -qx …` 在 `pipefail` 下會失敗（SIGPIPE），`e2e.sh` 改用 `grep … > /dev/null`。
- **Trash：** 2611.0002 "Placeholder tree matches the static tree" 印出 `NOTE Placeholder tree matches the static tree: dotfiles: .Trash`；extension 對 trash 的列舉回傳 `noSuchItem`，log 記錄 `fetchAndStartEnumeratingWithSettings … FP -1005`，沒有其他影響。

### A1–A10 的狀態

| # | 狀態 |
|---|---|
| A1 Domain 資料夾名稱 | ❌ **不成立。** 名稱是 `HostApp-HMSpike`（空白被移除；`CFBundleDisplayName` 不影響字首）。改用 `domain-path.txt` |
| A2 `open -W -a ... --args` 傳參數 | ✅ 參數有傳到，每個動作寫出對應的 `OK <action>`。`open` 的結束碼不是 HostApp 的結束碼。HostApp 很快結束時，`open -W` 有時印出 `Unable to block on application (GetProcessPID() returned …)` 並且立即回傳；這些時候結果檔案都已經存在。HostApp 已經在執行時的行為沒有測試 |
| A3 Terminal 讀取 group container 不會跳出權限提示 | ✅ 從 Claude Code 的 Bash（zsh）讀取和刪除 group container 裡的檔案，沒有權限提示。從 Terminal.app 執行沒有另外測試 |
| A4 `ls -lO` 顯示 `dataless` | ✅ 讀取前是 `uchg,compressed,dataless`，`cat` 以後是 `uchg`（2611.0002 "Placeholder tree matches the static tree"、2611.0002 "File downloads only when opened"） |
| A5 移除 domain 後 30 秒內刪除資料夾 | ⚠️ **有時不成立。** 穩定狀態下 1 秒內刪除（包括已經下載的內容）。快速重複重新安裝 app 以後，移除可能卡住超過 120 秒；`--setup-no-secret` 再 `--teardown` 約 5 秒內恢復 |
| A6 tokio runtime 只在 FFI 路徑提供 | ✅ 成立 |
| A7 Extension crash report 的名稱 | ✅ `~/Library/Logs/DiagnosticReports/FileProviderExtension-<日期時間>.ips`（`EXC_CRASH`、`SIGABRT`，根項目沒有檔名時） |
| A8 `~/Library/CloudStorage/` 就是 Finder 顯示的內容 | ⚠️ 未實測（只用命令列檢查） |
| A9 系統用 `fileproviderd` 載入 extension | ✅ `fileproviderd` 的 log：`Launching process with config: bundleID: com.eplin.hmsynology.fileprovider`，extension 從 `~/Applications/HostApp.app/Contents/PlugIns/FileProviderExtension.appex` 啟動 |
| A10 診斷檔案的 `documentSize` | ✅ 已回答：宣告 `nil` 會讀到 0 bytes；在 `item(for:)` 和列舉時先計算內容並宣告實際長度，可以讀到完整內容 |

[ASSUMPTION: 唯讀的 extension 用 `NSFeatureUnsupportedError` 拒絕寫入時，系統會不會一直重試，還沒有觀察到。]

### 給 spec 4 / spec 5 的教訓

1. **根項目必須有檔名。** `item(for: .rootContainer)` 回傳的項目 `filename` 不可以是空字串，否則 File Provider 會讓 extension 以 `SIGABRT` 結束，然後一直重新啟動它。
2. **宣告實際的 `documentSize`。** 宣告 `nil` 時，佔位檔的大小是 0，開檔以後讀到的也是 0 bytes。列舉和 `item(for:)` 時就要給實際大小（spec 4 用 Drive API 的 `size`）。
3. **使用者必須手動啟用。** 第一次註冊 domain 時，domain 是 `user-disabled`。使用者要在「系統設定 > 一般 > 登入項目與延伸功能 > File Providers」打開開關。App 不可以放在隱藏資料夾裡，否則清單不會列出它。HostApp（spec 5）要偵測這個狀態，並告訴使用者去哪裡啟用。
4. **啟用狀態會保留。** 移除再新增 domain、以及重新安裝 app，都不需要再次啟用。
5. **安裝或更新以後有重新載入期間。** 這段時間內 `add` 可能回傳 `-2001`（underlying `-2013`），或 domain 資料夾存在但還不能讀取。註冊 domain 時要重試，而且要確認 domain 可以使用，不能假設第一次 `add` 就成功。
6. **移除 domain 可能卡住。** `remove` 成功回傳，不代表 domain 已經移除。要確認 domain 不在 domain 清單裡、而且資料夾已經消失；卡住時，再新增一次然後移除，可以恢復。
7. **`fileproviderd` 可能重新啟動。** 快速重複新增、移除 domain 和重新安裝 app 時，觀察到系統的 `fileproviderd` 重新啟動過一次。它是所有 File Provider（包括官方 Synology Drive 和 OneDrive）共用的 daemon，所以正式產品要避免頻繁的新增和移除，測試也不要連續大量執行。
8. **Domain 資料夾的名稱由 macOS 決定。** 要用 `getUserVisibleURL(for: .rootContainer)` 取得路徑，不要自己組合名稱。

## 來源

1. https://developer.apple.com/documentation/fileprovider/synchronizing-files-using-file-provider-extensions
2. https://developer.apple.com/documentation/fileprovider/nsfileproviderreplicatedextension
3. https://developer.apple.com/documentation/fileprovider/synchronizing-the-file-provider-extension
4. https://developer.apple.com/help/account/reference/supported-capabilities-macos
5. https://developer.apple.com/forums/thread/721701
6. https://github.com/FilenCloudDienste/filen-ios-file-provider 、 https://github.com/FilenCloudDienste/filen-rs
7. https://developer.apple.com/forums/thread/812176
8. https://developer.apple.com/support/compare-memberships/
9. https://github.com/qopsc/rustFUSE/pull/21
10. https://claudiocambra.com/posts/build-file-provider-sync/
11. https://mozilla.github.io/uniffi-rs/latest/futures.html
12. https://docs.rs/objc2-file-provider/
13. https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy
14. https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains
15. https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.network.client
16. https://github.com/mozilla/uniffi-rs/blob/main/fixtures/futures/src/lib.rs
17. https://github.com/mozilla/application-services/tree/main/megazords/ios-rust
18. https://github.com/element-hq/matrix-rust-components-swift
19. https://github.com/bitwarden/sdk-swift
20. https://github.com/chinedufn/swift-bridge
21. https://github.com/yonaskolb/XcodeGen/blob/master/Docs/ProjectSpec.md
22. https://developer.apple.com/forums/thread/748036
23. https://developer.apple.com/documentation/fskit
