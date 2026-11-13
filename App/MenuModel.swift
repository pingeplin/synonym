import Shared

enum StatusTone: Equatable {
    case ok, idle, busy, warning, error
}

/// The part of the menu below the status lines.
enum MenuBody: Equatable {
    case none, signIn, enableExtension, relayConsent, certificate, sync, retryRegistration, retryRemoval
}

/// What the menu-bar popover shows for a state. The title and details are the lines of `HostStatusText`.
struct MenuModel: Equatable {
    let tone: StatusTone
    let title: String
    let details: [String]
    let body: MenuBody

    init(state: HostState, route: ConnectionRoute?, menuIsOpen: Bool, trafficRate: TrafficRate?) {
        let lines = HostStatusText.lines(state: state, route: route, menuIsOpen: menuIsOpen, trafficRate: trafficRate)
        title = lines.first ?? ""
        details = Array(lines.dropFirst())
        (tone, body) = Self.presentation(of: state)
    }

    private static func presentation(of state: HostState) -> (StatusTone, MenuBody) {
        switch state {
        case .signedOut: (.idle, .signIn)
        case .needsSignIn: (.warning, .signIn)
        case .registering, .signingOut: (.busy, .none)
        case .needsEnable: (.warning, .enableExtension)
        case .running: (.ok, .sync)
        case .offline: (.idle, .none)
        case .needsRelayConsent: (.warning, .relayConsent)
        case .needsCertificateTrust: (.warning, .certificate)
        case .error(.unreachable): (.error, .sync)
        case .error(.registerFailed): (.error, .retryRegistration)
        case .error(.removeFailed): (.error, .retryRemoval)
        }
    }
}
