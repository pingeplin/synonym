import SwiftUI

/// The status at the right of the 帳號 page title.
struct AccountStatus: View {
    let pane: AccountPane
    let isSigningIn: Bool

    var body: some View {
        HStack(spacing: 6) {
            StatusSign(tone: tone)
            Text(title)
        }
        .foregroundStyle(tone == .ok ? Palette.ok : Palette.secondaryText)
        .accessibilityElement(children: .combine)
    }

    private var tone: StatusTone {
        if isSigningIn { return .busy }
        switch pane {
        case .signedIn: return .ok
        case .signingOut: return .busy
        case .signIn, .otp, .certificate, .relayConsent: return .idle
        }
    }

    private var title: String {
        if isSigningIn { return "正在登入" }
        switch pane {
        case .signedIn: return "已登入"
        case .signingOut: return "正在登出"
        case .signIn, .otp, .certificate, .relayConsent: return "尚未登入"
        }
    }
}
