import SwiftUI

/// The question before the first connection through the QuickConnect relay.
struct RelayConsentPane: View {
    @ObservedObject var controller: HostController
    @State private var busy = false

    var body: some View {
        AccountPaneColumn {
            AccountPaneHeading(title: "需要你的同意")
            Text("無法直接連到 NAS。可以透過 Synology 的 QuickConnect relay 連線。Synology 的伺服器會結束 TLS 連線，所以 Synology 可以看到傳輸的內容。")
                .fixedSize(horizontal: false, vertical: true)
            Text("你可以之後在「連線」分頁改變這個選擇。")
                .foregroundStyle(Palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            AccountPaneActions {
                Button("不允許") { answer(allow: false) }
                    .buttonStyle(.synonymSecondary)
                Button("允許") { answer(allow: true) }
                    .buttonStyle(.synonymPrimary)
            }
            .disabled(busy)
        }
    }

    private func answer(allow: Bool) {
        busy = true
        Task {
            await controller.answerRelay(allow: allow)
            busy = false
        }
    }
}
