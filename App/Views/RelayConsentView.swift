import SwiftUI

struct RelayConsentView: View {
    @ObservedObject var controller: HostController

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("無法直接連到 NAS。可以透過 Synology 的 QuickConnect relay 連線。Synology 的伺服器會結束 TLS 連線，所以 Synology 可以看到傳輸的內容。")
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button("允許") { Task { await controller.answerRelay(allow: true) } }
                    .buttonStyle(.synonymPrimary)
                Button("不允許") { Task { await controller.answerRelay(allow: false) } }
                    .buttonStyle(.synonymSecondary)
            }
        }
    }
}
