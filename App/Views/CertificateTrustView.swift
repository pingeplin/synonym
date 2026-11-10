import SwiftUI

struct CertificateTrustView: View {
    @ObservedObject var controller: HostController
    let expected: String?
    let actual: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if controller.certificateActions.contains(.retry) {
                Text("NAS 的憑證和 Synology 公布的不同，可能有人攔截連線。")
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Text("請確認 \(controller.certificateTargetDescription) 的憑證：")
            }
            if let expected {
                Text("舊的 SHA-256：\(formatFingerprint(expected))").font(.caption.monospaced()).textSelection(.enabled)
            }
            Text("SHA-256：\(formatFingerprint(actual))").font(.caption.monospaced()).textSelection(.enabled)
            HStack {
                ForEach(controller.certificateActions, id: \.self) { action in
                    button(for: action)
                }
            }
        }
    }

    @ViewBuilder
    private func button(for action: CertificateAction) -> some View {
        switch action {
        case .trust: Button(expected == nil ? "信任" : "信任新的憑證") { Task { await controller.trustCertificate() } }
        case .retry: Button("重試") { Task { await controller.retryAfterCertificate() } }
        case .cancel: Button("取消") { controller.cancelSignInPrompt() }
        case .signOut: Button("登出") { Task { await controller.signOut() } }
        }
    }
}
