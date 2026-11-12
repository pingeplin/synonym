import Foundation

extension RelayChoice: Codable {
    public init(from decoder: Decoder) throws {
        switch try decoder.singleValueContainer().decode(String.self) {
        case "allow": self = .allow
        case "deny": self = .deny
        default: self = .ask
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .ask: try container.encode("ask")
        case .allow: try container.encode("allow")
        case .deny: try container.encode("deny")
        }
    }
}

extension ConnectTarget: Codable {
    private enum Key: String, CodingKey {
        case kind, id, host, port, trustedSha256
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Key.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "quickConnect":
            self = .quickConnect(id: try c.decode(String.self, forKey: .id))
        default:
            self = .direct(
                host: try c.decode(String.self, forKey: .host),
                port: try c.decode(UInt16.self, forKey: .port),
                trustedSha256: try c.decodeIfPresent(String.self, forKey: .trustedSha256)
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Key.self)
        switch self {
        case .quickConnect(let id):
            try c.encode("quickConnect", forKey: .kind)
            try c.encode(id, forKey: .id)
        case .direct(let host, let port, let trustedSha256):
            try c.encode("direct", forKey: .kind)
            try c.encode(host, forKey: .host)
            try c.encode(port, forKey: .port)
            try c.encodeIfPresent(trustedSha256, forKey: .trustedSha256)
        }
    }
}
