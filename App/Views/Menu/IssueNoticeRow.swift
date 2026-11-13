import SwiftUI

/// The entry to the issue list: how many items cannot sync, and a button that opens the list.
struct IssueNoticeRow: View {
    let notice: String
    let open: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            StatusSign(tone: .warning)
            Text(notice)
                .monospacedDigit()
                .lineLimit(1)
            Spacer(minLength: 0)
            Button(SyncStatusModel.issueButtonTitle, action: open)
                .buttonStyle(.synonymCompact)
        }
    }
}
