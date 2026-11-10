# 區域網路隱私權和 File Provider extension

日期：2026-11-10。用於 [2611.0008](../designs/2611.0008_extension_network_relay.md)。

## 證據來源

- **[V-raw]** 直接讀過原始資料：TN3179 的原文、GitHub issue 和 PR（`gh`）、Synology 社群和發行說明的 API JSON、Synology 發行的二進位檔。
- **[V-relay]** Apple Developer Forums 的頁面。網站擋住直接下載，所以經由一次摘要工具讀取；引文可能經過整理。
- **[I]** 推論。

## 1. 我們的實測（2026-11-10，macOS 26.7.2 25G332）

- HostApp `tech.radiw.synonym` 在「隱私權與安全性 → 區域網路」已允許；它可以登入、輪詢同一台 NAS。
- File Provider extension `tech.radiw.synonym.fileprovider` 連同一個 `host:port`：`NWPath.unsatisfiedReason == .localNetworkDenied`；列出資料夾得到 FP -1004（`ServerUnreachable`）。
- 系統設定只有一個「Synonym」項目，沒有 extension 的項目。
- `nehelper` 記錄 "UUID cache miss for tech.radiw.synonym"。

## 2. TN3179 [V-raw]

<https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy>（2026-10-06 版）

- "In general, app extensions share the Local Network privilege state of their container app."
- "If your app has app extensions, add the NSLocalNetworkUsageDescription and NSBonjourServices properties to the app's `Info.plist`, not to the app extension's."
- 只有 Network Extension 的 packet tunnel、app proxy、DNS proxy provider 不受限制。File Provider extension 不在例外清單裡。
- 區域網路的定義："A local network is an IP network associated with a broadcast-capable network interface. Such interfaces include Wi-Fi and Ethernet, but not cellular (WWAN) or VPN." loopback 不是可廣播的介面，所以不在範圍內 [I]。
- "Local network privacy uses your main executable UUID as part of its implementation."
- `AllowedEthernetLocalNetworkAddresses` / `AllowedWiFiLocalNetworkAddresses`（domain `com.apple.network.local-network`）：整台機器生效，要 `sudo`，要重新開機；macOS 15.5 開始有。
- Settings 的 +/- 按鈕從 macOS 27.2 開始才有。

## 3. Apple Developer Forums [V-relay]

- [thread 855251](https://developer.apple.com/forums/thread/855251)（FB24999927）：Secure ShellFish 的開發者回報 File Provider extension 連不到區網主機，主程式可以。UUID cache 命中、沒有共用 UUID、有 `network.client`；在 extension 加 `NSLocalNetworkUsageDescription` 沒有改變。DTS 回答："this seems like a bug in macOS 27.2, not an intentional policy change at this point nor there is a new entitlement, Info.plist key, or initialization step required." 另一則回覆建議用 27.3 beta 重測。
- [thread 841196](https://developer.apple.com/forums/thread/841196)（Quinn）：在一直重新建置的開發機上，TCC 類的子系統（包括區域網路隱私權）可能有奇怪的行為，建議用乾淨的機器或 VM 測試。這是開發機上的干擾因素，但不是根本原因：ShellFish 的正式使用者也有同樣的問題。
- [thread 814226](https://developer.apple.com/forums/thread/814226)：DTS 說在 Recovery 模式刪除 `com.apple.networkextension*.plist` 是「不受支援的」重設方法。

## 4. Nextcloud desktop [V-raw]

- Issue [#10885](https://github.com/nextcloud/desktop/issues/10885)、[#10996](https://github.com/nextcloud/desktop/issues/10996)、[#11267](https://github.com/nextcloud/desktop/issues/11267)：`FileProviderExt` 得到 "Local network prohibited"，主程式正常；設定裡沒有 extension 的項目；沒有提示。一位使用者說從 macOS 26.7 開始。
- [PR #11127](https://github.com/nextcloud/desktop/pull/11127)：在兩個 appex 的 plist 加 `NSLocalNetworkUsageDescription`，沒有受控的測試。之後 #10996 有兩則回報（27.0.1、15.8.1）說加了之後仍然被擋，extension 仍然沒有自己的規則。
- 使用者確認可用的繞過方法：經由非區網的路徑（WireGuard / Tailscale、公開 IP + hairpin NAT），或 `Allowed*LocalNetworkAddresses`。

## 5. Synology Drive Client [V-raw]

- 社群 [post 196561](https://community.synology.com/enu/forum/1/post/196561)（Synology 員工，2026-09-22）：原因是 "a macOS system defect related to Local Network Privacy"，第三方 File Provider extension 不會觸發授權提示，也不會自動出現在區域網路設定裡。
- 發行說明 4.0.4-17894（2026-10-28）："Fixed an issue where On-demand Sync tasks could fail to connect to Synology storage systems on macOS 27 or above."
- 4.0.3-17892 和 4.0.4-17894 的比較（解開安裝檔，沒有執行）：
  - 兩個版本的 app 和 appex 都沒有 `NSLocalNetworkUsageDescription`。
  - 4.0.4 的 appex 移除 `ProxyChannel`、`TunnelChannel`、`DriveChannelFactory`、"Failed to open channel with ip: '"；新增 "Failed to open relay channel through local port:"、"cloud-drive-ui did not relay connection"、"No relay port in the daemon config"。
  - 4.0.4 的主程式 `cloud-drive-ui` 新增 `file-provider-socket-relay.cpp`、"Relay: failed to connect #%llu to %s:%d"、"Relay: no request from the extension"。
  - 結論 [I]：extension 連到本機 port，由主程式開出到 NAS 的連線。傳輸方式是 loopback TCP 是從 "local port" 和以前的 `127.0.0.1` 日誌推論的。
  - Synology 的主程式沒有 sandbox；我們的有，所以需要 `network.server`。

## 6. reqwest 0.13.5 的 proxy 路徑 [V-raw，原始碼]

- `Proxy::all("http://127.0.0.1:PORT")` 加 `Proxy::basic_auth` 或 `custom_http_auth`；`ClientBuilder::proxy`。
- HTTPS 經過 proxy：hyper-util 的 `Tunnel` 只連 proxy，送 `CONNECT host:port` 和 `Proxy-Authorization`；`407` 變成 `ProxyAuthRequired`。之後在 tunnel 裡用我們的 `rustls::ClientConfig` 做 TLS，ServerName 是 URL 的 host（`reqwest connect.rs:841-882`、`hyper-util tunnel.rs:134-180`）。
- 目標的 DNS 解析在 proxy（HostApp）那一側。
- `connector_layer` 的型別是封閉的，不能用自己的 stream 建立連線。
- IPv6 字面位址：proxy 路徑把含括號的 host 交給 `ServerName::try_from`，可能失敗 [I]。
