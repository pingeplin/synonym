import SwiftUI

struct ConnectionTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.connection.title) {
            SettingsRow(title: "目前連線方式") {
                Text(controller.route?.settingsName ?? "—")
                    .foregroundStyle(Palette.secondaryText)
            }
            SettingsRow(
                title: "Synology relay",
                note: "無法直連時，經由 Synology 的伺服器連線。目前：\(controller.relayChoice.settingsName)。",
                isLast: true
            ) {
                if controller.relayChoice != .ask {
                    Button("改回每次詢問") { controller.askBeforeRelay() }
                        .buttonStyle(.synonymSecondary)
                }
            }
        }
    }
}
