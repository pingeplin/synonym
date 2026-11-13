import SwiftUI

/// A horizontal bar that is filled up to `fraction` (0…1). The text beside it says the value.
struct ProgressBar: View {
    let fraction: Double
    var height: CGFloat = 6

    var body: some View {
        GeometryReader { geometry in
            Capsule()
                .fill(Palette.primaryFill)
                .frame(width: geometry.size.width * fraction)
        }
        .frame(height: height)
        .background(Palette.track, in: Capsule())
        .accessibilityHidden(true)
    }
}
