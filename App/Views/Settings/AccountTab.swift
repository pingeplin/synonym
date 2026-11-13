import SwiftUI

struct AccountTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.account.title) {
            pane.padding(.top, 12)
        }
    }

    @ViewBuilder
    private var pane: some View {
        switch controller.accountPane {
        case .signIn, .otp:
            SignInView(controller: controller)
        case .certificate(let expected, let actual):
            CertificateTrustView(controller: controller, expected: expected, actual: actual)
        case .relayConsent:
            RelayConsentView(controller: controller)
        case .signingOut:
            Text("正在登出…")
        case .signedIn:
            if let summary = controller.accountSummary {
                SettingsRow(title: summary.account, note: summary.target, isLast: true) {
                    Button("登出") { Task { await controller.signOut() } }
                        .buttonStyle(.synonymSecondary)
                }
            }
        }
    }
}
