import Combine

enum SettingsTab: String, CaseIterable, Identifiable {
    case account, general, connection, advanced, about

    var id: String { rawValue }

    var title: String {
        switch self {
        case .account: "帳號"
        case .general: "一般"
        case .connection: "連線"
        case .advanced: "進階"
        case .about: "關於"
        }
    }
}

/// The selected tab of the Settings window. The menu sets it before it opens the window.
@MainActor
final class SettingsNavigation: ObservableObject {
    @Published var tab: SettingsTab = .account
}
