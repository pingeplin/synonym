import Shared

/// What the 帳號 tab of the Settings window shows.
enum AccountPane: Equatable {
    case signIn(reauthenticate: Bool)
    case otp
    case certificate(expected: String?, actual: String)
    case relayConsent
    case signingOut
    case signedIn

    init(state: HostState, needsOtp: Bool) {
        switch state {
        case .needsCertificateTrust(let expected, let actual): self = .certificate(expected: expected, actual: actual)
        case .needsRelayConsent: self = .relayConsent
        case .signingOut: self = .signingOut
        case .signedOut, .error(.removeFailed): self = needsOtp ? .otp : .signIn(reauthenticate: false)
        case .needsSignIn: self = needsOtp ? .otp : .signIn(reauthenticate: true)
        case .registering, .needsEnable, .running, .offline, .paused, .error: self = .signedIn
        }
    }
}

/// The status at the right of the 帳號 page title.
struct AccountHeadline: Equatable {
    let tone: StatusTone
    let title: String

    /// `hasAccount`: an account is stored. `isSigningIn`: a sign-in call is running.
    init(pane: AccountPane, hasAccount: Bool, isSigningIn: Bool) {
        switch pane {
        case .signedIn: (tone, title) = (.ok, "已登入")
        case .signingOut: (tone, title) = (.busy, "正在登出")
        case .signIn, .otp, .certificate, .relayConsent:
            if isSigningIn {
                (tone, title) = (.busy, "正在登入")
            } else if hasAccount {
                (tone, title) = (.warning, "需要處理")
            } else {
                (tone, title) = (.idle, "尚未登入")
            }
        }
    }
}

/// The signed-in account as the Settings window shows it.
struct AccountSummary: Equatable {
    let account: String
    let target: String
}

extension ConnectTarget {
    /// The QuickConnect ID, or `host:port`.
    var displayName: String {
        switch self {
        case .direct(let host, let port, _): "\(host):\(port)"
        case .quickConnect(let id): id
        }
    }
}
