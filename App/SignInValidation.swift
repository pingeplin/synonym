import Foundation
import Shared

struct SignInForm: Equatable {
    enum Target: Equatable {
        case quickConnect(String)
        case address(String)
    }

    var target: Target
    var account: String
    var password: String
}

enum SignInField: Hashable {
    case target, account, password
}

/// The sign-in answers so far; written only after a successful sign-in.
struct SignInDraft: Equatable {
    var target: ConnectTarget
    var account: String
    var password: String
    var relayChoice: RelayChoice
}

extension ConnectTarget {
    var isQuickConnect: Bool {
        if case .quickConnect = self { true } else { false }
    }

    func trusting(_ sha256: String) -> ConnectTarget {
        switch self {
        case .quickConnect: self
        case .direct(let host, let port, _): .direct(host: host, port: port, trustedSha256: sha256)
        }
    }
}

struct SignInFieldErrors: Error {
    let errors: [SignInField: String]
}

enum SignInValidator {
    private static let defaultPort: UInt16 = 5001

    static func validate(_ form: SignInForm, relayChoice: RelayChoice) -> Result<SignInDraft, SignInFieldErrors> {
        var errors: [SignInField: String] = [:]
        var target: ConnectTarget?
        switch form.target {
        case .quickConnect(let id):
            let id = id.trimmingCharacters(in: .whitespacesAndNewlines)
            if id.isEmpty {
                errors[.target] = "請輸入 QuickConnect ID"
            } else {
                target = .quickConnect(id: id)
            }
        case .address(let address):
            if isIPv6Literal(address) {
                errors[.target] = "不支援 IPv6 位址，請改用主機名稱或 IPv4 位址"
            } else {
                target = parseAddress(address)
                if target == nil {
                    errors[.target] = "位址的格式是 host 或 host:port（port 1–65535）"
                }
            }
        }
        let account = form.account.trimmingCharacters(in: .whitespacesAndNewlines)
        if account.isEmpty {
            errors[.account] = "請輸入帳號"
        }
        if form.password.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            errors[.password] = "請輸入密碼"
        }
        guard errors.isEmpty, let target else {
            return .failure(SignInFieldErrors(errors: errors))
        }
        return .success(SignInDraft(target: target, account: account, password: form.password, relayChoice: relayChoice))
    }

    /// `[…]` or two or more colons. TLS through the relay cannot use an IPv6 literal as the
    /// server name (spec 2611.0008).
    private static func isIPv6Literal(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("[") || trimmed.filter { $0 == ":" }.count >= 2
    }

    /// `host` (port 5001) or `host:port` with a port in 1–65535.
    private static func parseAddress(_ text: String) -> ConnectTarget? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = trimmed.split(separator: ":", omittingEmptySubsequences: false).map(String.init)
        guard let host = parts.first, !host.isEmpty, parts.count <= 2 else {
            return nil
        }
        var port = defaultPort
        if parts.count == 2 {
            guard let value = UInt16(parts[1]), value >= 1 else { return nil }
            port = value
        }
        return .direct(host: host, port: port, trustedSha256: nil)
    }

    /// Signing in again to the same direct address keeps the certificate the user trusted, so a
    /// changed certificate shows as `CertificateChanged` with the old fingerprint.
    static func keepingPin(_ draft: SignInDraft, stored: @autoclosure () -> ConnectTarget?) -> SignInDraft {
        guard case .direct(let host, let port, nil) = draft.target,
              case .direct(let storedHost, let storedPort, let pin?) = stored(),
              storedHost == host, storedPort == port
        else {
            return draft
        }
        var pinned = draft
        pinned.target = .direct(host: host, port: port, trustedSha256: pin)
        return pinned
    }
}
