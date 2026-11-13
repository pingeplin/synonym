import SwiftUI

/// A certificate fingerprint with its label.
struct FingerprintBlock: View {
    let label: String
    let sha256: String

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(Palette.secondaryText)
            Text(formatFingerprint(sha256))
                .font(.system(size: 12, design: .monospaced))
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Palette.sidebar, in: RoundedRectangle(cornerRadius: 6))
        }
    }
}
