import SwiftUI

/// The certificate decision is made in the Settings window. The menu only points to it.
struct MenuCertificateNotice: View {
    let openAccount: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("請在「設定」的「帳號」中確認 NAS 的憑證。")
                .fixedSize(horizontal: false, vertical: true)
            Button("開啟設定", action: openAccount)
                .buttonStyle(.synonymPrimary)
        }
    }
}
