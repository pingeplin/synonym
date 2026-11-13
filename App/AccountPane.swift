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
        case .registering, .needsEnable, .running, .offline, .error: self = .signedIn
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
