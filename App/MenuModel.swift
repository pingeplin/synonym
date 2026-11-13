import Shared

enum StatusTone: Equatable {
    case ok, idle, busy, warning, error, paused
}

/// The part of the menu below the status lines.
enum MenuBody: Equatable {
    case none, signIn, enableExtension, relayConsent, certificate, sync, retryRegistration, retryRemoval, resume
}

/// What the menu-bar popover shows for a state. The title and details are the lines of `HostStatusText`.
struct MenuModel: Equatable {
    let tone: StatusTone
    let title: String
    /// Why the state is what it is; shown below the title.
    let reason: String?
    let details: [String]
    let body: MenuBody
    /// The Settings tab that a second button beside the action opens.
    let settingsShortcut: SettingsTab?

    init(state: HostState, route: ConnectionRoute?, menuIsOpen: Bool, trafficRate: TrafficRate?) {
        let lines = HostStatusText.lines(state: state, route: route, menuIsOpen: menuIsOpen, trafficRate: trafficRate)
        title = lines.first ?? ""
        details = Array(lines.dropFirst())
        (tone, body) = Self.presentation(of: state)
        reason = HostStatusText.reason(for: state)
        settingsShortcut = Self.settingsShortcut(of: state)
    }

    private static func settingsShortcut(of state: HostState) -> SettingsTab? {
        switch state {
        case .error(.registerFailed), .error(.removeFailed): .advanced
        default: nil
        }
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
        case .paused: (.paused, .resume)
        }
    }
}
