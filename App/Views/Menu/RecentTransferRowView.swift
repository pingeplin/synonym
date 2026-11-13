import Shared
import SwiftUI

struct RecentTransferRowView: View {
    let row: RecentTransferRow
    let retry: (ErrorClass) -> Void

    var body: some View {
        HStack(spacing: 10) {
            RoundSign(row.sign)
            VStack(alignment: .leading, spacing: 0) {
                TransferName(name: row.name)
                Text(row.detail)
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .lineLimit(1)
                    .foregroundStyle(row.isFailure ? Palette.error : Palette.secondaryText)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
            if let errorClass = row.retry {
                Button(RecentTransferRow.retryTitle) { retry(errorClass) }
                    .buttonStyle(.synonymCompact)
            }
        }
    }
}
