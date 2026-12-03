import Shared

extension ConnectionRoute {
    /// The menu's line for this route (spec 2611.0007, "Menu shows the current connection route").
    /// It never shows an address.
    var statusLine: String {
        "連線方式：\(name)"
    }

    var name: String {
        switch self {
        case .lanSmartDns, .lanIp: "區域網路直連"
        case .ddns: "DDNS 直連"
        case .wanSmartDns, .wanIp: "網際網路直連"
        case .relay: "Synology 中繼"
        case .direct: "直接位址"
        }
    }
}
