import Shared
import SwiftUI

/// Below the actions: the issue notice, then the running transfers or the finished ones.
struct MenuSyncList: View {
    let sync: SyncStatusModel
    let openIssues: () -> Void
    let retry: (ErrorClass) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            separator
            if let notice = sync.issueNotice {
                IssueNoticeRow(notice: notice, open: openIssues)
                if hasTransfers {
                    separator
                }
            }
            ForEach(sync.activeRows) { row in
                ActiveTransferRowView(row: row)
            }
            if let more = sync.moreLine {
                Text(more)
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Palette.secondaryText)
            }
            if !sync.recentRows.isEmpty {
                Text(SyncStatusModel.recentTitle)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Palette.secondaryText)
                ForEach(sync.recentRows) { row in
                    RecentTransferRowView(row: row, retry: retry)
                }
            }
        }
    }

    private var hasTransfers: Bool {
        !sync.activeRows.isEmpty || !sync.recentRows.isEmpty
    }

    private var separator: some View {
        Rectangle().fill(Palette.divider).frame(height: 1)
    }
}
