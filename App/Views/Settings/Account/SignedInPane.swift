import SwiftUI

/// The signed-in account, with the sign-out button.
struct SignedInPane: View {
    let summary: AccountSummary?
    let signOut: () -> Void

    var body: some View {
        SettingsRow(title: summary?.account ?? "已登入", note: summary?.target, isLast: true) {
            Button("登出", action: signOut)
                .buttonStyle(.synonymSecondary)
        }
    }
}
