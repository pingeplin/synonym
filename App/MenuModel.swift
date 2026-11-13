import Foundation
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
    /// The transfers and the issue notice below the actions.
    let sync: SyncStatusModel

    /// `now` in Unix milliseconds. While transfers run, the title counts them, and the progress
    /// of `sync` replaces the details and the action.
    init(
        state: HostState, route: ConnectionRoute?, menuIsOpen: Bool, trafficRate: TrafficRate?,
        activity: ActivityDigest = .empty, now: Int64 = 0, timeZone: TimeZone = .current
    ) {
        let lines = HostStatusText.lines(state: state, route: route, menuIsOpen: menuIsOpen, trafficRate: trafficRate)
        sync = SyncStatusModel(state: state, digest: activity, trafficRate: trafficRate, now: now, timeZone: timeZone)
        if let syncingTitle = sync.title {
            title = syncingTitle
            details = []
            (tone, body) = (.busy, .none)
        } else {
            title = lines.first ?? ""
            details = Array(lines.dropFirst())
            (tone, body) = Self.presentation(of: state)
        }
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
