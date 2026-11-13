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
}
