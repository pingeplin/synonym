import SwiftUI

/// The status at the right of the 帳號 page title.
struct AccountStatus: View {
    let headline: AccountHeadline

    var body: some View {
        HStack(spacing: 6) {
            StatusSign(tone: headline.tone)
            Text(headline.title)
        }
        .foregroundStyle(color)
        .accessibilityElement(children: .combine)
    }

    private var color: Color {
        switch headline.tone {
        case .ok: Palette.ok
        case .warning: Palette.warning
        case .error: Palette.error
        case .idle, .busy, .paused: Palette.secondaryText
        }
    }
}
