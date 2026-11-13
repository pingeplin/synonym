import SwiftUI

struct MenuContent: View {
    @ObservedObject var controller: HostController
    @ObservedObject var navigation: SettingsNavigation
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(controller.statusLines, id: \.self) { line in
                Text(line)
            }
            content
            Divider()
            footer
        }
        .padding(14)
        .frame(width: 340)
        .onAppear { controller.menuOpened() }
        .onDisappear { controller.menuClosed() }
    }

    @ViewBuilder
    private var content: some View {
        switch controller.menuModel.body {
        case .signIn:
            Button("登入") { navigation.show(.account, with: openSettings) }
        case .certificate:
            Button("開啟設定") { navigation.show(.account, with: openSettings) }
        case .enableExtension:
            EnableExtensionView()
        case .relayConsent:
            RelayConsentView(controller: controller)
        case .sync:
            Button("立即同步") { controller.syncNow() }
        case .retryRegistration:
            Button("重試") { Task { await controller.retryRegistration() } }
        case .retryRemoval:
            Button("重試") { Task { await controller.retryRemoval() } }
        case .none:
            EmptyView()
        }
    }

    private var footer: some View {
        HStack {
            Button("設定") { navigation.show(navigation.tab, with: openSettings) }
            Spacer()
            Button("結束") { NSApplication.shared.terminate(nil) }
        }
    }
}
