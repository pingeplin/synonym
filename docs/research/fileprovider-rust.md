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
| 系統會不會載入用付費 team 簽章的 extension | ⚠️ 預期可以，但還要做一次 spike 確認 |
| Keychain access group 在 app 和 extension 之間共用 | ⚠️ 付費 team 應該可以，還沒測試 |
| 純 Rust 的 `.appex` | ❌ 沒有實際例子 |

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
