import Foundation
import Network
import Shared

/// The decisions of the loopback CONNECT relay (spec 2611.0008, Data Flow). `RelayServer` only
/// does the I/O around them.

/// Why a CONNECT target is allowed or refused. Only the kind is logged, never the address.
enum RelayTargetKind: String {
    case listed, quickConnectService, ipLiteral, hostName

    var isAllowed: Bool {
        self == .listed || self == .quickConnectService
    }
}

/// The kind of a target and, when it is allowed, the host to connect to: the allow-list entry
/// itself or the validated lowercase name, never the text of the request.
struct RelayDecision: Equatable {
    let kind: RelayTargetKind
    let upstreamHost: String?
}

enum RelayAllowList {
    private static let quickConnectDomain = ".quickconnect.to"
    /// SmartDNS names that resolve to LAN addresses: allowed only when listed.
    private static let smartDNSDomain = ".direct.quickconnect.to"

    /// `<label>.quickconnect.to:443` with a letters-digits-hyphens name, except SmartDNS names
    /// under `direct.quickconnect.to`: Serv.php and the Synology relay. Needs no allow-list.
    static func isQuickConnectService(host: String, port: UInt16) -> Bool {
        guard port == 443, let name = hostName(host) else { return false }
        return name.hasSuffix(quickConnectDomain) && !name.hasSuffix(smartDNSDomain)
    }

    /// `targets` are the addresses the HostApp's own core may connect to.
    static func decide(host: String, port: UInt16, targets: [RelayTarget]) -> RelayTargetKind {
        evaluate(host: host, port: port, targets: targets).kind
    }

    /// A target is listed only when its bytes equal an entry's, ignoring ASCII case alone. Any
    /// other target must be a letters-digits-hyphens name, so an IP literal, a scope (`%`) or
    /// brackets never pass the QuickConnect rule.
    static func evaluate(host: String, port: UInt16, targets: [RelayTarget]) -> RelayDecision {
        let key = asciiLowercased(host)
        if let entry = targets.first(where: { $0.port == port && asciiLowercased($0.host) == key }) {
            return RelayDecision(kind: .listed, upstreamHost: entry.host)
        }
        if isQuickConnectService(host: host, port: port), let name = hostName(host) {
            return RelayDecision(kind: .quickConnectService, upstreamHost: name)
        }
        let literal = host.contains(":") || IPv4Address(host) != nil
        return RelayDecision(kind: literal ? .ipLiteral : .hostName, upstreamHost: nil)
    }

    /// The endpoint for an allowed host: an IPv4 or IPv6 address without a scope, or a name.
    static func endpointHost(_ host: String) -> NWEndpoint.Host {
        if let v4 = IPv4Address(host), !host.contains("%") {
            return .ipv4(v4)
        }
        if let v6 = IPv6Address(host), !host.contains("%") {
            return .ipv6(v6)
        }
        return .name(host, nil)
    }

    /// The lowercase name when `host` is dot-separated labels of 1–63 ASCII letters, digits and
    /// hyphens (no empty label, so no leading or trailing dot); otherwise nil.
    static func hostName(_ host: String) -> String? {
        let bytes = asciiLowercased(host)
        guard !bytes.isEmpty, bytes.count <= 253 else { return nil }
        let labels = bytes.split(separator: UInt8(ascii: "."), omittingEmptySubsequences: false)
        let valid = labels.allSatisfy { label in
            (1...63).contains(label.count) && label.allSatisfy { byte in
                (UInt8(ascii: "a")...UInt8(ascii: "z")).contains(byte)
                    || (UInt8(ascii: "0")...UInt8(ascii: "9")).contains(byte)
                    || byte == UInt8(ascii: "-")
            }
        }
        return valid ? String(decoding: bytes, as: UTF8.self) : nil
    }

    /// UTF-8 bytes with only `A`–`Z` lowered; compared as bytes, so no Unicode folding applies.
    private static func asciiLowercased(_ text: String) -> [UInt8] {
        text.utf8.map { (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains($0) ? $0 + 0x20 : $0 }
    }
}

/// The answer to a request head: the status and kind to refuse with, or where to connect.
enum RelayAdmission: Equatable {
    case refused(status: Int, kind: RelayTargetKind?)
    case allowed(upstreamHost: String, port: UInt16, kind: RelayTargetKind)

    /// Checks in order: request line 400, method 405, token 407, target 400, allow-list 403.
    /// `targets` is asked only after the token passes and never for a QuickConnect service.
    static func evaluate(head: Data, token: RelayToken?, targets: RelayTargetSource?) async -> RelayAdmission {
        guard let request = ConnectRequest.parse(head: head) else {
            return .refused(status: 400, kind: nil)
        }
        guard request.method == "CONNECT" else {
            return .refused(status: 405, kind: nil)
        }
        guard let token, token.matches(proxyAuthorization: request.proxyAuthorization) else {
            return .refused(status: 407, kind: nil)
        }
        guard let port = request.port, !request.host.isEmpty else {
            return .refused(status: 400, kind: nil)
        }
        let allowList = RelayAllowList.isQuickConnectService(host: request.host, port: port)
            ? []
            : await targets?.relayTargets() ?? []
        let decision = RelayAllowList.evaluate(host: request.host, port: port, targets: allowList)
        guard decision.kind.isAllowed, let upstreamHost = decision.upstreamHost else {
            return .refused(status: 403, kind: decision.kind)
        }
        return .allowed(upstreamHost: upstreamHost, port: port, kind: decision.kind)
    }
}

/// The relay's secret. Its description never shows the bytes.
struct RelayToken: Equatable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    static let byteCount = 32

    private let bytes: [UInt8]

    init(bytes: [UInt8]) {
        precondition(bytes.count == Self.byteCount, "a relay token has 32 bytes")
        self.bytes = bytes
    }

    /// 64 lowercase hex digits.
    var hex: String {
        bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// Whether the header is exactly `Bearer <hex>`. Compares every byte, so the time does not
    /// depend on where a difference is.
    func matches(proxyAuthorization: String?) -> Bool {
        let expected = Array("Bearer \(hex)".utf8)
        guard let given = proxyAuthorization.map({ Array($0.utf8) }), given.count == expected.count else {
            return false
        }
        var difference: UInt8 = 0
        for index in expected.indices {
            difference |= expected[index] ^ given[index]
        }
        return difference == 0
    }

    var description: String { "RelayToken([REDACTED])" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The request head a client sends to the relay.
struct ConnectRequest: Equatable {
    let method: String
    /// Without brackets for `[v6]:port`.
    let host: String
    /// nil when the target is not `host:port` or `[v6]:port` with a port in 1–65535.
    let port: UInt16?
    let proxyAuthorization: String?

    /// nil when the request line is not `<method> <target> HTTP/1.x`. Header names are matched
    /// without case.
    static func parse(head: Data) -> ConnectRequest? {
        let lines = String(decoding: head, as: UTF8.self).components(separatedBy: "\r\n")
        let parts = lines[0].split(separator: " ", omittingEmptySubsequences: false)
        guard parts.count == 3, !parts[0].isEmpty, !parts[1].isEmpty, isHTTP1(parts[2]) else {
            return nil
        }
        var authorization: String?
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            if line[..<colon].trimmingCharacters(in: .whitespaces).lowercased() == "proxy-authorization" {
                authorization = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            }
        }
        let (host, port) = authority(String(parts[1]))
        return ConnectRequest(method: String(parts[0]), host: host, port: port, proxyAuthorization: authorization)
    }

    private static func isHTTP1(_ version: Substring) -> Bool {
        version.count == 8 && version.hasPrefix("HTTP/1.") && version.last?.isASCII == true && version.last?.isNumber == true
    }

    private static func authority(_ target: String) -> (String, UInt16?) {
        if target.hasPrefix("[") {
            guard let close = target.firstIndex(of: "]") else { return (target, nil) }
            let host = String(target[target.index(after: target.startIndex)..<close])
            let rest = target[target.index(after: close)...]
            guard rest.hasPrefix(":"), !host.contains("%"), IPv6Address(host) != nil else { return (host, nil) }
            return (host, port(rest.dropFirst()))
        }
        guard let colon = target.lastIndex(of: ":") else { return (target, nil) }
        let host = String(target[..<colon])
        guard !host.isEmpty, !host.contains(":") else { return (target, nil) }
        return (host, port(target[target.index(after: colon)...]))
    }

    private static func port(_ text: Substring) -> UInt16? {
        guard !text.isEmpty, text.count <= 5, text.allSatisfy({ $0.isASCII && $0.isNumber }),
              let value = Int(text), (1...65535).contains(value)
        else {
            return nil
        }
        return UInt16(value)
    }
}
