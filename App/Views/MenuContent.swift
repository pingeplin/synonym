import SwiftUI

struct MenuContent: View {
    @ObservedObject var controller: HostController
    @ObservedObject var navigation: SettingsNavigation
    @Environment(\.openSettings) private var openSettings
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let model = controller.menuModel
        VStack(alignment: .leading, spacing: 10) {
            MenuStatusRow(tone: model.tone, title: model.title) {
                MoreMenu(
                    openSettings: { navigation.show(navigation.tab, with: openSettings, closing: dismiss) },
                    quit: { NSApplication.shared.terminate(nil) }
                )
            }
            if !model.details.isEmpty {
                MenuDetailLines(lines: model.details)
            }
            content(for: model.body)
        }
        .font(.system(size: 13))
        .foregroundStyle(Palette.text)
        .padding(14)
        .frame(width: 340, alignment: .leading)
        .background(Palette.surface)
        .onAppear { controller.menuOpened() }
        .onDisappear { controller.menuClosed() }
    }

    @ViewBuilder
    private func content(for body: MenuBody) -> some View {
        switch body {
        case .signIn:
            primaryButton("登入") { navigation.show(.account, with: openSettings, closing: dismiss) }
        case .certificate:
            MenuCertificateNotice { navigation.show(.account, with: openSettings, closing: dismiss) }
        case .enableExtension:
            EnableExtensionView()
        case .relayConsent:
            RelayConsentView(controller: controller)
        case .sync:
            primaryButton("立即同步") { controller.syncNow() }
        case .retryRegistration:
            primaryButton("重試") { Task { await controller.retryRegistration() } }
        case .retryRemoval:
            primaryButton("重試") { Task { await controller.retryRemoval() } }
        case .none:
            EmptyView()
        }
    }

    private func primaryButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(.synonymPrimary)
    }
}
