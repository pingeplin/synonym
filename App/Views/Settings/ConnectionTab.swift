import SwiftUI

struct ConnectionTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.connection.title) {
            if controller.relayChoice != .ask {
                SettingsRow(title: "Synology relay", note: controller.relayChoice == .allow ? "允許" : "不允許", isLast: true) {
                    Button("改回每次詢問") { controller.askBeforeRelay() }
                        .buttonStyle(.synonymSecondary)
                }
            }
        }
    }
}
