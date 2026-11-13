import Shared

extension RelayChoice {
    var settingsName: String {
        switch self {
        case .ask: "每次詢問"
        case .allow: "允許"
        case .deny: "不允許"
        }
    }
}
