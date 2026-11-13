import Combine

enum SettingsTab: String, CaseIterable, Identifiable {
    case account, general, connection, advanced, issues, about

    var id: String { rawValue }

    var title: String {
        switch self {
        case .account: "帳號"
        case .general: "一般"
        case .connection: "連線"
        case .advanced: "進階"
        case .issues: "問題"
        case .about: "關於"
        }
    }

    /// The tabs of the sidebar. 「問題」 is there only with issues, or while it is selected:
    /// it does not go away under the user when the last issue goes.
    static func shown(hasIssues: Bool, selected: SettingsTab) -> [SettingsTab] {
        allCases.filter { $0 != .issues || hasIssues || selected == .issues }
    }
}

/// The selected tab of the Settings window. The menu sets it before it opens the window.
@MainActor
final class SettingsNavigation: ObservableObject {
    @Published var tab: SettingsTab = .account

    /// A request to open the Settings window from outside a view: the app was opened again
    /// while it runs. The menu-bar label performs it, because only a view can open Settings.
    let openRequests = PassthroughSubject<SettingsTab?, Never>()
}
