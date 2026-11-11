# Finder 什麼時候下載整個資料夾

日期：2026-11-12。macOS 26.7.2（25G332）。起因：專案負責人回報「展開資料夾後就開始下載裡面的內容」。

## 結論

- 展開（▸）或打開資料夾只會列出內容，子項目是佔位檔，不下載。
- 點資料夾名稱旁的**雲朵圖示**（或選單的「立即下載」）時，Finder 要求系統**遞迴**下載整個資料夾。這是系統行為，provider 沒有公開的方法可以關掉雲朵圖示。
- `NSExtensionFileProviderAllowsContextualMenuDownloadEntry = 0` 只會拿掉右鍵選單的「立即下載」，不影響雲朵圖示（`NSFileProviderItem.h:709`，以及 Finder 的反組譯）。

## 證據

**實測記錄（2026-11-11 23:29，`log show --info --debug`）**

- 23:29:57.662 和 23:29:57.826 有兩次點擊（一次連按兩下）。
- 第一次點擊後 3 毫秒，`fileproviderd` 發出 `Read options: 20001` 的 file coordination claim，並記錄 `requested … to provide item … options: w---r---- (0x20001)`。
- 第二次點擊時，Finder 記錄 `[com.apple.Finder:FileProvider] Download is already pending for item <FPItem … f:"v{3}o" p:root …>`。所以兩次點擊都進入 Finder 的下載流程，而不是打開資料夾的流程。
- 之後 `fileproviderd` 為這個資料夾底下的 32 個檔案排定 `fetch-content`，全部帶同一個 `sched:userInitiated` 時間戳，約 7 GB。
- 同一段時間只被展開的另一個資料夾，14 個子項目都是 dataless，沒有任何 `fetch-content`。

**反組譯（同一版 macOS 的 Finder、FileProvider.framework、FileProviderDaemon）**

- `0x20000` 是私有的讀取選項，意思是遞迴提供內容。`-[FPDCoordinator coordinateAtURL:recursively:request:handler:]` 在 `recursively` 為 YES 時使用 `0x20001`。呼叫它的只有 `FPDDownloadOperation`（下載動作）和 move writer（複製、搬移）。
- Finder 裡只有一個函式排定下載。它的呼叫者只有：列表顯示的雲朵圖示的 click handler（三處）和 `cmdDownloadNow:`。連按兩下和打開的程式碼不會呼叫它。
- 資料夾在「是雲端項目、是資料夾、還沒有遞迴下載完」時得到 `FPActionDownloadRecursively`。
- `requestDownloadForItemWithIdentifier` 不是遞迴的（`NSFileProviderManager.h:568-571`）。

**排除的原因**

`childItemCount`、`contentPolicy`（沒有實作就是 lazy）、`.allowsEvicting`、`supportsSyncingTrash`、唯讀資料夾：在讀過的程式碼裡都不是觸發條件。

## 還沒有實測的部分

「連按兩下資料夾名稱（不碰到雲朵圖示）不會下載」是從反組譯和上面的對照推論的，還沒有單獨實測。Extension 現在會記錄每次下載要求是不是來自 Finder 或系統（`download requested: fileViewer=… system=…`）。它不能記錄程式名稱：`NSFileProviderRequest.requestingExecutable` 只有在 app 由 MDM 設定檔安裝時才有值（`NSFileProviderRequest.h:40-44`）。所以下一次實測要搭配 `fileproviderd` 和 Finder 的記錄來確認。
