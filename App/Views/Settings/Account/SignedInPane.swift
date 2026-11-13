import SwiftUI

/// The signed-in account with the sign-out button, then the storage row when its value is known.
struct SignedInPane: View {
    let summary: AccountSummary?
    let storage: StorageUsage?
    let signOut: () -> Void

    var body: some View {
        SettingsRow(title: summary?.account ?? "已登入", note: summary?.target, isLast: storage == nil) {
            Button("登出", action: signOut)
                .buttonStyle(.synonymSecondary)
        }
        if let storage {
            StorageRow(usage: storage)
        }
    }
}
