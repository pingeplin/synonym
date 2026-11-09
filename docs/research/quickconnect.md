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

1. **Raw TCP tunnel（採用）**：`relay_dn` / `relay_ip` : `relay_port`。TLS 是端對端的。每個 service id 有自己的 relay port。
2. **Web portal proxy**：`https://<alias>.<relay_region>.quickconnect.to:443`。Synology 的伺服器會在中間解開 TLS，而且只能傳 HTTP。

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

## 6. Relay 能傳送什麼

- DSM `entry.cgi`：可以，用 `dsm_https` 走 raw tunnel。
- Drive 6690：可以。[C] 的 log 顯示：LAN 6690 失敗、hole punch 逾時，之後透過 `cloudstation` 的 relay port 連線成功。

## 已驗證 / 未驗證

| 項目 | 狀態 |
|---|---|
| `get_server_info` 請求和回應格式 | ✅ 實測 |
| `errno 4` + `sites` 區域轉向 | ✅ 實測 |
| `ezid` = md5(數字 serverID) | ✅ 實測 |
| SmartDNS LAN 名稱 + SNI 可以通過系統 TLS 驗證 | ✅ 實測 |
| `dsm_https` 回傳 NAS 自訂 HTTPS port | ✅ 實測 |
| relay 可以傳送 6690 | ✅ Drive Client log |
| `request_tunnel` 的確切 body | ❌ 沒有送過（會讓 NAS 開 tunnel） |
| relay 路徑上的 TLS 驗證方式 | ❌ Drive 允許不信任的憑證，之後怎麼驗證不清楚 |
| `mainapp_*` / `dsm_portal_*` 是否有效 | ❌ 開發用 NAS 回傳 suberrno 3，無法判斷 |
| hole punch | ❌ 沒有研究 |
