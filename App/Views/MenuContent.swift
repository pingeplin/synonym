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
                    pauseAction: controller.pauseAction,
                    togglePause: { Task { await controller.togglePause() } },
                    openSettings: { navigation.show(navigation.tab, with: openSettings, closing: dismiss) },
                    quit: { NSApplication.shared.terminate(nil) }
                )
            }
            if let reason = model.reason {
                Text(reason)
                    .foregroundStyle(Palette.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let progress = model.sync.progress {
                SyncProgressSummary(progress: progress)
            } else if !model.details.isEmpty {
                MenuDetailLines(lines: model.details)
            }
            actions(for: model)
            if model.sync.hasList {
                MenuSyncList(
                    sync: model.sync,
                    openIssues: { navigation.show(.issues, with: openSettings, closing: dismiss) },
                    retry: { errorClass in Task { await controller.retryIssues(errorClass) } }
                )
            }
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
    private func actions(for model: MenuModel) -> some View {
        if let tab = model.settingsShortcut {
            HStack(spacing: 8) {
                content(for: model.body)
                Button("開啟設定") { navigation.show(tab, with: openSettings, closing: dismiss) }
                    .buttonStyle(.synonymSecondary)
            }
        } else {
            content(for: model.body)
        }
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
        case .resume:
            primaryButton("繼續同步") { Task { await controller.resumeSync() } }
        case .none:
            EmptyView()
        }
    }

    private func primaryButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action).buttonStyle(.synonymPrimary)
    }
}
