import Shared

extension ConnectionRoute {
    /// The route's name alone: `statusLine` without its 「連線方式：」 label.
    var settingsName: String {
        let label = "連線方式："
        let line = statusLine
        return line.hasPrefix(label) ? String(line.dropFirst(label.count)) : line
    }
}

extension RelayChoice {
    var settingsName: String {
        switch self {
        case .ask: "每次詢問"
        case .allow: "允許"
        case .deny: "不允許"
        }
    }
}
