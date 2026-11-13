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
        switch pane {
        case .signedIn: .ok
        case .signingOut: .busy
        case .signIn, .otp: isSigningIn ? .busy : .idle
        case .certificate, .relayConsent: .idle
        }
    }

    private var title: String {
        switch pane {
        case .signedIn: "已登入"
        case .signingOut: "正在登出"
        case .signIn, .otp: isSigningIn ? "正在登入" : "尚未登入"
        case .certificate, .relayConsent: "尚未登入"
        }
    }
}
