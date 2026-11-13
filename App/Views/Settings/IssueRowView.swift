import SwiftUI

/// One item that cannot sync: sign, name, reason, and the button for it.
struct IssueRowView: View {
    let row: IssueRow
    let perform: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                RoundSign(row.sign)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.name)
                        .fontWeight(.medium)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(row.reason)
                        .font(.system(size: 12))
                        .foregroundStyle(Palette.error)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 0)
                Button(row.actionTitle, action: perform)
                    .buttonStyle(.synonymCompact)
                    .fixedSize()
            }
            .padding(.vertical, 10)
            if let hint = row.hint {
                Text(hint)
                    .font(.system(size: 12))
                    .foregroundStyle(Palette.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 34)
                    .padding(.bottom, 10)
            }
        }
    }
}
