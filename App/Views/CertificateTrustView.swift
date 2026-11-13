import SwiftUI

struct CertificateTrustView: View {
    @ObservedObject var controller: HostController
    let expected: String?
    let actual: String
    @State private var busy = false

    var body: some View {
        AccountPaneColumn {
            AccountPaneHeading(title: "無法確認這台 NAS 的身分")
            Text(explanation).fixedSize(horizontal: false, vertical: true)
            if let expected {
                FingerprintBlock(label: "上次信任的指紋", sha256: expected)
            }
            FingerprintBlock(label: "這次收到的指紋", sha256: actual)
            AccountPaneActions {
                ForEach(controller.certificateActions.reversed(), id: \.self) { action in
                    button(for: action)
                }
            }
            .disabled(busy)
        }
    }

    private var explanation: String {
        if controller.certificateActions.contains(.retry) {
            "NAS 的憑證和 Synology 公布的不同，可能有人攔截連線。"
        } else {
            "\(controller.certificateTargetDescription) 的憑證和上次不同，或不是由受信任的機構簽發。只有在你確定這是你的 NAS 時，才信任這個憑證。"
        }
    }

    @ViewBuilder
    private func button(for action: CertificateAction) -> some View {
        switch action {
        case .trust:
            Button("信任這個憑證") { run { await controller.trustCertificate() } }
                .buttonStyle(.synonymPrimary)
        case .retry:
            Button("重試") { run { await controller.retryAfterCertificate() } }
                .buttonStyle(.synonymPrimary)
        case .cancel:
            Button("取消") { controller.cancelSignInPrompt() }
                .buttonStyle(.synonymSecondary)
        case .signOut:
            Button("登出") { run { await controller.signOut() } }
                .buttonStyle(.synonymSecondary)
        }
    }

    private func run(_ action: @escaping @MainActor () async -> Void) {
        busy = true
        Task {
            await action()
            busy = false
        }
    }
}
