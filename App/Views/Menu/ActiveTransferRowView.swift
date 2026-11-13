import SwiftUI

struct ActiveTransferRowView: View {
    let row: ActiveTransferRow

    var body: some View {
        HStack(spacing: 10) {
            RoundSign(row.sign)
            VStack(alignment: .leading, spacing: 4) {
                TransferName(name: row.name)
                ProgressBar(fraction: row.fraction, height: 4)
                HStack(spacing: 8) {
                    Text(row.detail)
                    Spacer(minLength: 0)
                    if let percent = row.percent {
                        Text(percent)
                    }
                }
                .font(.system(size: 12))
                .monospacedDigit()
                .lineLimit(1)
                .foregroundStyle(Palette.secondaryText)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// A file name on one line; a long name loses its middle, so the extension stays.
struct TransferName: View {
    let name: String

    var body: some View {
        Text(name)
            .fontWeight(.medium)
            .lineLimit(1)
            .truncationMode(.middle)
    }
}
