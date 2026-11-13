import SwiftUI

/// The 「NAS 空間」 row: with a quota, the usage above a bar; without one, the usage at the right.
struct StorageRow: View {
    let usage: StorageUsage

    var body: some View {
        if let fraction = usage.fraction {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 12) {
                    Text(StorageUsage.title).fontWeight(.medium)
                    Spacer(minLength: 0)
                    value
                }
                StorageBar(fraction: fraction)
                Text(usage.note)
                    .font(.system(size: 12))
                    .foregroundStyle(Palette.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.vertical, 12)
            .accessibilityElement(children: .combine)
        } else {
            SettingsRow(title: StorageUsage.title, note: usage.note, isLast: true) {
                value.fixedSize()
            }
        }
    }

    private var value: some View {
        Text(usage.text)
            .monospacedDigit()
            .foregroundStyle(Palette.secondaryText)
    }
}

private struct StorageBar: View {
    let fraction: Double

    var body: some View {
        GeometryReader { geometry in
            Capsule()
                .fill(Palette.primaryFill)
                .frame(width: geometry.size.width * fraction)
        }
        .frame(height: 6)
        .background(Palette.track, in: Capsule())
        .accessibilityHidden(true)
    }
}
