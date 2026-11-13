import SwiftUI

struct AccountTab: View {
    @ObservedObject var controller: HostController
    @State private var isSigningIn = false

    var body: some View {
        SettingsPage(title: SettingsTab.account.title) {
            AccountStatus(pane: controller.accountPane, isSigningIn: isSigningIn)
        } content: {
            pane
        }
    }

    @ViewBuilder
    private var pane: some View {
        switch controller.accountPane {
        case .signIn, .otp:
            SignInView(controller: controller, reauthenticate: needsReauthentication, busy: $isSigningIn)
        case .certificate(let expected, let actual):
            CertificateTrustView(controller: controller, expected: expected, actual: actual)
        case .relayConsent:
            RelayConsentPane(controller: controller)
        case .signingOut:
            EmptyView()
        case .signedIn:
            if let summary = controller.accountSummary {
                SignedInPane(summary: summary) { Task { await controller.signOut() } }
            }
        }
    }

    private var needsReauthentication: Bool {
        controller.accountPane == .signIn(reauthenticate: true)
    }
}
