import SwiftUI

/// The 22-point round sign at the start of a transfer row or an issue row.
struct RoundSign: View {
    let symbol: String
    let tint: Color
    let fill: Color
    let label: String

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(tint)
            .frame(width: 22, height: 22)
            .background(fill, in: Circle())
            .accessibilityLabel(label)
    }
}

extension RoundSign {
    init(_ sign: TransferSign) {
        let label = sign.accessibilityLabel
        switch sign {
        case .download: self.init(symbol: "arrow.down", tint: Palette.text, fill: Palette.track, label: label)
        case .upload: self.init(symbol: "arrow.up", tint: Palette.text, fill: Palette.track, label: label)
        case .failed: self.init(symbol: "exclamationmark", tint: Palette.error, fill: Palette.errorBackground, label: label)
        case .completed: self.init(symbol: "checkmark", tint: Palette.ok, fill: Palette.okBackground, label: label)
        }
    }

    init(_ sign: IssueSign) {
        let symbol = sign == .locked ? "lock.fill" : "exclamationmark"
        self.init(symbol: symbol, tint: Palette.error, fill: Palette.errorBackground, label: sign.accessibilityLabel)
    }
}
