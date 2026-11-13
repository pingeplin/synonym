import SwiftUI

/// The sum of the running transfers: a bar, the sizes at the left and the rates at the right.
struct SyncProgressSummary: View {
    let progress: SyncProgress

    var body: some View {
        VStack(spacing: 5) {
            ProgressBar(fraction: progress.fraction)
            HStack(spacing: 8) {
                Text(progress.sizeText)
                Spacer(minLength: 0)
                Text(progress.rateText)
            }
            .font(.system(size: 12))
            .monospacedDigit()
            .lineLimit(1)
            .foregroundStyle(Palette.secondaryText)
        }
        .accessibilityElement(children: .combine)
    }
}
