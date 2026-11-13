import SwiftUI

/// The items that could not be sent to the NAS, each with its reason and one action.
struct IssuesTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        let list = controller.issueList
        SettingsPage(title: list.title) {
            if !list.retryClasses.isEmpty {
                Button(IssueListModel.retryAllTitle) { Task { await controller.retryAll(list) } }
                    .buttonStyle(.synonymCompact)
            }
        } content: {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(list.rows) { row in
                        IssueRowView(row: row) { Task { await controller.perform(row) } }
                        if row.id != list.rows.last?.id {
                            Divider().overlay(Palette.divider)
                        }
                    }
                }
            }
            if let note = list.retryNote {
                Divider().overlay(Palette.divider)
                Text(note)
                    .font(.system(size: 12))
                    .foregroundStyle(Palette.secondaryText)
                    .padding(.top, 10)
            }
        }
    }
}
