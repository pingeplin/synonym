# QuickConnect 協定調查

日期：2026-11-09。Synology 沒有公開這個協定。以下內容來自官方 JS、官方 Android 函式庫（反編譯）、官方 Drive Client 8.0.3，以及對開發用 NAS 的實測。

## 證據來源

- **[A]** Synology 目前提供的 web portal JS：`https://<id>.quickconnect.to/connect_lib.*.bundle.js`（Last-Modified 2025-04-24）
- **[B]** Synology Android relay 函式庫（反編譯）：`github.com/SendyYao/DSPlayer@0b05a67`，`app/src/main/java/com/synology/sylib/syhttp3/relay/`
- **[C]** Synology Drive Client 8.0.3：`cloud-drive-daemon` 的字串和 `daemon.log`
- **[D]** 對開發用 NAS 實際呼叫 `Serv.php` 和 pingpong
- **[E]** [QuickConnect White Paper (2023-06)](https://global.download.synology.com/download/Document/Software/WhitePaper/Os/DSM/All/enu/Synology_QuickConnect_White_Paper_enu.pdf)
- **[F]** 第三方程式碼：[nullvoidptr/qcon](https://github.com/nullvoidptr/qcon)、[wujingwe/quickconnect-interceptor](https://github.com/wujingwe/quickconnect-interceptor)、[steventong/SynologySwiftKit](https://github.com/steventong/SynologySwiftKit)、[N4S4/synology-api](https://github.com/N4S4/synology-api)

## 1. 解析 ID

`POST https://global.quickconnect.to/Serv.php`（中國：`global.quickconnect.cn`）。Body 是 JSON，用 `text/plain` 送出。可以送一個物件，或一個物件陣列。

```json
{"version":1,"command":"get_server_info","serverID":"<alias>","id":"dsm_https","get_ca_fingerprints":true}
```

Service id：

| id | 用途 | 證據 |
|---|---|---|
| `dsm_https` / `dsm` | DSM web API（`entry.cgi`）。回傳的 port 是 NAS 自訂的 HTTPS port，不一定是 5001 | [B] [D] |
| `cloudstation` | Drive 同步協定（port 6690） | [C] [D] |
| `mainapp_https` / `mainapp_http` | 新版 web portal | [A] |
| `dsm_portal_https` / `dsm_portal` | 舊版 web portal | [F] |

沒有 `drive` 這個 id。

## 2. 回應

```json
{"command":"get_server_info","errno":0,"version":1,
 "env":{"control_host":"usc.quickconnect.to","relay_region":"tw3"},
 "server":{"serverID":"<9 位數字，不是 alias>","ds_state":"CONNECTED",
   "ddns":"NULL","fqdn":"NULL","external":{"ip":"..","ipv6":".."},
   "interface":[{"ip":"192.168.x.x","ipv6":[{"address":"..","scope":"link|global"}],"name":"eth0"}],
   "ca_fingerprints":["<sha256 hex>"],"pingpong_path":"","redirect_prefix":"",
   "udp_punch_port":0},
 "service":{"port":6690,"ext_port":0,
   "relay_ip":"..","relay_dn":"synr-<region>.<id>.direct.quickconnect.to","relay_port":0,
   "https_ip":"..","https_port":443},
 "smartdns":{"host":"<id>.direct.quickconnect.to","lan":["192-168-x-x.<id>.direct.quickconnect.to"],
   "external":"syn4-...<id>.direct.quickconnect.to","externalv6":"syn6-...","hole_punch":".."}}
```

- 字串 `"NULL"` 表示這個欄位沒有值。
- 回應 header `X-QC-CLIENT-IP` 是 client 的公開 IP。
- 每個 service 的 `relay_region` 可以不同。
- **2026-11-09 實測（`dsm_https`，見 §7）：** 上面的範例和實際回應有 3 點不同：
  - `ca_fingerprints` 有 **2 個**值。
  - 沒有 tunnel 時，`service` **完全沒有** `relay_ip`、`relay_dn`、`relay_port` 欄位（不是 `relay_port: 0`）。送過 `request_tunnel` 以後，`get_server_info` 的 `service` 才有這些欄位（tunnel 存在期間）。
  - `service` 多了 `pingpong: "UNKNOWN"` 和 `pingpong_desc: []`。

### 錯誤和區域轉向

- `errno 4` 加上非空的 `sites`（例如 `["dec.quickconnect.to"]`）：把同一個請求重送到 `https://<site>/Serv.php`。**已實測。**
- `errno 4` 的 `suberrno`：0 = NAS 離線，1 = 找不到 alias，2 = 找不到 NAS 資訊，3 = 找不到 service 或沒有權限。
- 其他 `errno`：16 = client 被封鎖，19 = relay 被停用，30 = 違規，31 = 版本太舊。
- `ds_state != CONNECTED`：[A] 會送出 `wakeup` long-poll。

## 3. Relay（`request_tunnel`）

只有在 `get_server_info` 沒有回傳 `relay_ip`/`relay_port` 時才送。送到 `https://<env.control_host>/Serv.php`：

```json
{"version":1,"command":"request_tunnel","serverID":"<alias>","id":"dsm_https","location":"tw","platform":"macOS 15"}
```

兩種 relay 路徑：

1. **Raw TCP tunnel（原本計畫採用）**：`relay_dn` / `relay_ip` : `relay_port`。TLS 是端對端的。每個 service id 有自己的 relay port。
2. **Web portal proxy**：`https://<alias>.<relay_region>.quickconnect.to:443`。Synology 的伺服器會在中間解開 TLS，而且只能傳 HTTP。

**2026-11-09 實測（`dsm_https`，見 §7）：** 對 `dsm_https` 送 `request_tunnel`，回傳的 relay 位址就是第 2 種：`relay_ip` = `relay_dn` = `https_ip` = `<alias>.<relay_region>.quickconnect.to`，`relay_port` = `https_port` = 443。這個 host 用 Synology 自己的公開憑證結束 TLS。我們**沒有**看到 `dsm_https` 的 raw TCP tunnel（第 1 種）。上面「TLS 是端對端的」的說法，對 `dsm_https` 沒有證據。

## 4. 連線順序和身分驗證

- [B] 的順序：LAN SmartDNS → LAN IP → WAN DDNS (SmartDNS) → DDNS → WAN IP (SmartDNS) → WAN IP → hole punch → relay tunnel。每一組要等前一組失敗才開始。
- [A] 另外：如果 `ext_port != 0` 而且 `ext_port != port`，也要嘗試 `ext_port`。
- 探測：`GET /webman/pingpong.cgi?action=cors&quickconnect=true`。如果有 `pingpong_path`，改用它，並加上 `redirect_prefix`。回應：`{"success":true,"ezid":"..."}`。
- **`ezid` = md5(數字 `server.serverID`)**，不是 alias 的 md5。**已實測。**
- Drive Client 不使用 pingpong，它直接測試 6690 同步協定。
- Hole punch（UDP）不在範圍內。

## 5. TLS（已實測）

- 直接連 LAN IP：NAS 回傳自簽的 `CN=synology` 憑證，系統驗證會失敗。
- 連 `https://<smartdns.lan 名稱>:port`：NAS 回傳 Let's Encrypt 憑證，系統驗證會通過。NAS 依照 SNI 選憑證，所以 SNI/Host 必須是 SmartDNS 名稱。
- 備案：用 `ca_fingerprints`（SHA-256）做憑證釘選。Drive Client 有這樣做（log：「Compare fingerprints success with quickconnect server and drive server」）。
- 不要信任所有憑證。
- **2026-11-09 實測（見 §7）：** 直接連 LAN IP（沒有 SNI）時，NAS 只送出 1 張憑證：自簽的 `CN=synology`（issuer `CN=Synology Inc. CA`，不送出）。這張 leaf 的 SHA-256(DER) 等於 `ca_fingerprints` 的其中一個值（第 2 個）。SNI 是 `synology`、任意名稱或 IP 時，結果相同。SNI 是任何 SmartDNS 名稱時，NAS 送出 Let's Encrypt 憑證鏈，沒有一張符合 `ca_fingerprints`。

## 6. Relay 能傳送什麼

- DSM `entry.cgi`：可以，用 `dsm_https`。但 2026-11-09 實測顯示，這條路徑是 Synology 結束 TLS 的 relay，不是 raw tunnel（見 §7 L3）。
- Drive 6690：可以。[C] 的 log 顯示：LAN 6690 失敗、hole punch 逾時，之後透過 `cloudstation` 的 relay port 連線成功。

## 7. syno-connect 實測（2026-11-09，spec 2611.0003 的 live 情境，"Off-LAN endpoint uses a WAN route" 以外）

開發用 Mac 和 NAS 在同一個區網。只讀取，沒有登入，沒有寫入。下面的值都已經去除真實的 ID、serverID、IP、host 名稱和指紋。先用 `openssl s_client` 和 Python 觀察，再用 `cargo test -p syno-connect --features live --test live` 執行這些 live 情境。

### L1：區網連線

- `endpoint()` 回傳 `LanSmartDns`，TLS `SystemRoots`，0.94 秒（≤ 3 秒）。
- 用 `control_client` 呼叫 `SYNO.API.Info`（`query=SYNO.API.Auth`）成功。

### L2：`ca_fingerprints`（前提 #2）

- 格式：2 個值，每個都是 64 個小寫 hex 字元，沒有分隔符號。
- LAN IP（沒有 SNI，TLS 1.3）只送出 1 張憑證（leaf `CN=synology`）。
  - leaf 的 SHA-256(DER) = `ca_fingerprints[1]`。leaf 的 SHA-256(SPKI) 不符合任何值。
  - `ca_fingerprints[0]` 不符合 NAS 送出的任何憑證（測試了沒有 SNI、`synology`、任意名稱、IP、SmartDNS 名稱）。它可能是沒有送出的 `Synology Inc. CA` 憑證，或 NAS 上的其他憑證；無法確認。
- 用 `Pinned(ca_fingerprints)`（只比對 leaf）連線成功，pingpong 的 `ezid` 正確。
- 另外：`openssl s_client -tls1_2 -noservername` 沒有收到憑證；TLS 1.3 正常。原因沒有調查（rustls 使用 TLS 1.3）。

### L3：relay（前提 #1）

- 第一次 `get_server_info`：沒有任何 relay 欄位，所以需要 `request_tunnel`。
- `request_tunnel` 送到 `env.control_host`，回應 HTTP 200、`errno 0`。回應格式和 `get_server_info` 相同（`env`、`server`、`service`、`smartdns`），但沒有 `ca_fingerprints`。
- 兩種 body 都成功，回應的 relay 欄位完全相同：
  - `{"version":1,"command":"request_tunnel","serverID":"<alias>","id":"dsm_https","location":"<env.relay_region>","platform":"macOS 26"}`
  - `{"version":1,"command":"request_tunnel","serverID":"<alias>","id":"dsm_https"}`（產品程式碼使用這個）
- 回應的 `service`：`relay_ip` = `relay_dn` = `https_ip` = `<alias>.<relay_region>.quickconnect.to`（`relay_ip` 不是 IP），`relay_port` = `https_port` = 443，另外有 `vpn_ip`。`env.relay_region` 從 `tw` 變成 `tw3`。
- 之後的 `get_server_info` 也回傳同樣的 relay 欄位（tunnel 存在期間）。
- 憑證：
  - SNI = relay host：Let's Encrypt `CN=tw3.quickconnect.to`（SAN `*.tw3.quickconnect.to`）。
  - 沒有 SNI：Sectigo `CN=*.re.cs.quickconnect.to`。
  - 兩者都不符合 `ca_fingerprints`。NAS 自己沒有 SNI 時送出 `CN=synology`，所以 **TLS 在 Synology 的伺服器結束，不是在 NAS 結束**。
- `Pinned(ca_fingerprints)`：握手失敗。`endpoint()` 回傳 `NoReachableCandidate`（`Relay: invalid peer certificate: ApplicationVerificationFailure`）。
- `SystemRoots`：握手成功，pingpong `ezid` 正確，`SYNO.API.Info` 成功。也就是說，這條路徑可以傳送 `dsm_https`，但 Synology 的伺服器可以看到明文（帳號、密碼、檔案內容）。
- **結論：前提 #1 的「relay 是端對端 TLS，可以用 `ca_fingerprints` 釘選」不成立。** 這是 spec 2611.0003 的 STOP 條件，需要開發者決定。
- **開發者決定（2026-11-09）：** 使用這個 relay，驗證方式是 `SystemRoots`（SNI = `relay_dn`）+ `ezid`，但第一次需要時詢問使用者（`RelayPolicy`，預設 `Ask`）。
- **L3 重跑（`RelayPolicy::Allow`）：** `endpoint()` 回傳 `Relay`、`SystemRoots`，`ezid` 正確，`SYNO.API.Info` 成功。這次 tunnel 仍然存在，`get_server_info` 已經有 relay 欄位，所以沒有送 `request_tunnel`。Relay 的憑證仍然不符合 `ca_fingerprints`。

### L4：WAN SmartDNS（前提 #3）

- 從區網連 `smartdns.external`：TCP `Connection refused`，沒有 TLS 握手。記錄為「無法從區網內測試」，改由 2611.0003 "Off-LAN endpoint uses a WAN route" 驗證。
- `service.ext_port` 是 0，而且連線是「拒絕」不是「逾時」。可能是路由器沒有轉送這個 port，也可能是路由器不支援 hairpin NAT。如果是前者，區網外只能透過 relay 連線。

## 已驗證 / 未驗證

| 項目 | 狀態 |
|---|---|
| `get_server_info` 請求和回應格式 | ✅ 實測 |
| `errno 4` + `sites` 區域轉向 | ✅ 實測 |
| `ezid` = md5(數字 serverID) | ✅ 實測 |
| SmartDNS LAN 名稱 + SNI 可以通過系統 TLS 驗證 | ✅ 實測 |
| `dsm_https` 回傳 NAS 自訂 HTTPS port | ✅ 實測 |
| relay 可以傳送 6690 | ✅ Drive Client log |
| `request_tunnel` 的 body | ✅ 實測（§7 L3）：4 個欄位就足夠；`location`、`platform` 不影響結果 |
| `request_tunnel` 的回應格式 | ✅ 實測（§7 L3）：和 `get_server_info` 相同，relay 欄位在 `service.*` |
| `dsm_https` 的 relay 是端對端 TLS、可以用 `ca_fingerprints` 釘選 | ❌ 實測不成立（§7 L3）：relay host 是 `<alias>.<region>.quickconnect.to:443`，Synology 結束 TLS |
| `dsm_https` 透過 relay（Synology 結束 TLS）可以使用 | ✅ 實測（§7 L3）：`SystemRoots` + `ezid` + `SYNO.API.Info` 成功；syno-connect 採用，需要使用者同意（`RelayPolicy`） |
| `ca_fingerprints` 包含 NAS leaf 憑證 DER 的 SHA-256 | ✅ 實測（§7 L2）：2 個值中的 1 個；另一個值的來源不明 |
| LAN IP + `Pinned(ca_fingerprints)` | ✅ 實測（§7 L2） |
| QuickConnect ID 區網連線 ≤ 3 秒 | ✅ 實測（§7 L1）：0.94 秒，`LanSmartDns` |
| WAN SmartDNS 名稱通過系統 TLS 驗證 | ❓ 無法從區網內測試（§7 L4，connection refused）；等 2611.0003 "Off-LAN endpoint uses a WAN route" |
| WAN IP 的憑證和 LAN IP 相同 | ❓ 等 2611.0003 "Off-LAN endpoint uses a WAN route" |
| `mainapp_*` / `dsm_portal_*` 是否有效 | ❌ 開發用 NAS 回傳 suberrno 3，無法判斷 |
| hole punch | ❌ 沒有研究 |
