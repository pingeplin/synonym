import SwiftUI

struct MenuContent: View {
    @ObservedObject var controller: HostController

    static func symbol(for state: HostState) -> String {
        switch state {
        case .running: "externaldrive.connected.to.line.below"
        case .offline, .error(.unreachable): "externaldrive.badge.xmark"
        case .needsRelayConsent, .needsCertificateTrust, .needsEnable, .needsSignIn, .error: "externaldrive.badge.exclamationmark"
        default: "externaldrive"
        }
    }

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
        switch controller.state {
        case .signedOut, .needsSignIn:
            SignInView(controller: controller)
        case .needsEnable:
            EnableExtensionView()
        case .needsRelayConsent:
            RelayConsentView(controller: controller)
        case .needsCertificateTrust(let expected, let actual):
            CertificateTrustView(controller: controller, expected: expected, actual: actual)
        case .running, .error(.unreachable):
            Button("立即同步") { controller.syncNow() }
        case .error(.registerFailed):
            Button("重試") { Task { await controller.retryRegistration() } }
        case .error(.removeFailed):
            Button("重試") { Task { await controller.retryRemoval() } }
        case .registering, .offline, .signingOut:
            EmptyView()
        }
    }

    private var footer: some View {
        HStack {
            SettingsLink { Text("設定…") }
            Spacer()
            if controller.isSignedIn {
                Button("登出") { Task { await controller.signOut() } }
            }
            Button("結束") { NSApplication.shared.terminate(nil) }
        }
    }
}
