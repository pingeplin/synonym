/// The five forms of the "≃" mark in the menu bar.
enum MarkVariant: Equatable, CaseIterable {
    case connected, notReady, offline, attention, paused

    init(_ state: HostState) {
        switch state {
        case .running: self = .connected
        case .signedOut, .registering, .signingOut: self = .notReady
        case .offline, .error(.unreachable): self = .offline
        case .paused: self = .paused
        case .needsEnable, .needsSignIn, .needsRelayConsent, .needsCertificateTrust, .error: self = .attention
        }
    }

    /// An issue while the sync runs needs the user, as the other `attention` states do.
    init(state: HostState, hasIssues: Bool) {
        let variant = MarkVariant(state)
        self = variant == .connected && hasIssues ? .attention : variant
    }
}
