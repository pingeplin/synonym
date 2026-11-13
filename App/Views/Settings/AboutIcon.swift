import SwiftUI

/// The app icon of the design: the mark on a navy square, the same in light and dark.
struct AboutIcon: View {
    private static let navy = Color(light: 0x0F1D40, dark: 0x0F1D40)
    private static let side: CGFloat = 56

    var body: some View {
        MarkView(variant: .connected, side: Self.side * 0.65)
            .foregroundStyle(Palette.sky)
            .frame(width: Self.side, height: Self.side)
            .background(Self.navy, in: RoundedRectangle(cornerRadius: Self.side * 5.4 / 24))
            .accessibilityElement()
            .accessibilityLabel("Synonym App 圖示")
    }
}
