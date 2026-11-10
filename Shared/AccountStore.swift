import Foundation
import Security

/// What the HostApp and the extension share outside the keychain. No password or `did`.
public struct AccountConfig: Codable, Equatable, Sendable {
    public static let defaultPollInterval = 30

    public var target: ConnectTarget
    public var account: String
    public var relayChoice: RelayChoice
    public var pollIntervalSeconds: Int

    public init(target: ConnectTarget, account: String, relayChoice: RelayChoice, pollIntervalSeconds: Int = defaultPollInterval) {
        self.target = target
        self.account = account
        self.relayChoice = relayChoice
        self.pollIntervalSeconds = pollIntervalSeconds
    }

    /// `relayFile` only for the extension: the HostApp's own connections never use the relay.
    public func coreConfig(storePath: String, relayFile: String? = nil) -> CoreConfig {
        CoreConfig(
            target: target,
            account: account,
            storePath: storePath,
            relayPolicy: relayChoice,
            pageSize: Identifiers.defaultPageSize,
            relayFile: relayFile
        )
    }
}

/// Set by the extension when only the HostApp can resolve an error (spec 2611.0006, ErrorMapping).
public enum PendingAttention: Codable, Equatable, Sendable {
    case relayConsent
    case certificateUntrusted(sha256: String)
    case certificateChanged(expected: String, actual: String)
}

public protocol AccountStoring: Sendable {
    func loadConfig() -> AccountConfig?
    func saveConfig(_ config: AccountConfig) throws
    func clearConfig()
    func loadSecrets(account: String) throws -> Secrets?
    func saveSecrets(_ secrets: Secrets, account: String) throws
    /// Deletes the secrets of every account.
    func deleteSecrets() throws
    func loadPendingAttention() -> PendingAttention?
    func savePendingAttention(_ attention: PendingAttention)
    func clearPendingAttention()
}

public protocol KeychainAccess: Sendable {
    func read(service: String, account: String) throws -> Data?
    func write(_ data: Data, service: String, account: String) throws
    /// Deletes every item of `service`; succeeds when there is none.
    func delete(service: String) throws
}

/// App Group `UserDefaults` for the configuration, the keychain for the secrets.
public final class AccountStore: AccountStoring, @unchecked Sendable {
    static let configKey = "account-config"
    static let attentionKey = "pending-attention"

    private let defaults: UserDefaults
    private let keychain: KeychainAccess

    public init(defaults: UserDefaults, keychain: KeychainAccess) {
        self.defaults = defaults
        self.keychain = keychain
    }

    /// The store both processes use; nil when the App Group is not available.
    public static func shared() -> AccountStore? {
        guard let defaults = UserDefaults(suiteName: Identifiers.appGroup) else {
            return nil
        }
        return AccountStore(defaults: defaults, keychain: SystemKeychain(accessGroup: Identifiers.keychainAccessGroup))
    }

    public func loadConfig() -> AccountConfig? {
        decode(AccountConfig.self, key: Self.configKey)
    }

    public func saveConfig(_ config: AccountConfig) throws {
        defaults.set(try JSONEncoder().encode(config), forKey: Self.configKey)
    }

    public func clearConfig() {
        defaults.removeObject(forKey: Self.configKey)
    }

    public func loadSecrets(account: String) throws -> Secrets? {
        guard let data = try keychain.read(service: Identifiers.keychainService, account: account) else {
            return nil
        }
        return try JSONDecoder().decode(StoredSecrets.self, from: data).secrets
    }

    public func saveSecrets(_ secrets: Secrets, account: String) throws {
        let data = try JSONEncoder().encode(StoredSecrets(secrets))
        try keychain.write(data, service: Identifiers.keychainService, account: account)
    }

    public func deleteSecrets() throws {
        try keychain.delete(service: Identifiers.keychainService)
    }

    public func loadPendingAttention() -> PendingAttention? {
        decode(PendingAttention.self, key: Self.attentionKey)
    }

    public func savePendingAttention(_ attention: PendingAttention) {
        if let data = try? JSONEncoder().encode(attention) {
            defaults.set(data, forKey: Self.attentionKey)
        }
    }

    public func clearPendingAttention() {
        defaults.removeObject(forKey: Self.attentionKey)
    }

    private func decode<T: Decodable>(_ type: T.Type, key: String) -> T? {
        defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(type, from: $0) }
    }
}

/// The keychain JSON: `{ password, device_name, did }`.
private struct StoredSecrets: Codable {
    let password: String
    let device_name: String?
    let did: String?

    init(_ secrets: Secrets) {
        password = secrets.password
        device_name = secrets.deviceName
        did = secrets.did
    }

    var secrets: Secrets {
        Secrets(password: password, deviceName: device_name, did: did)
    }
}

public struct KeychainError: Error, CustomStringConvertible {
    public let status: OSStatus

    public var description: String {
        "keychain status \(status)"
    }
}

/// Generic passwords in the data-protection keychain, shared through an access group.
public struct SystemKeychain: KeychainAccess {
    private let accessGroup: String

    public init(accessGroup: String) {
        self.accessGroup = accessGroup
    }

    public func read(service: String, account: String) throws -> Data? {
        var query = baseQuery(service: service)
        query[kSecAttrAccount as String] = account
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound {
            return nil
        }
        guard status == errSecSuccess, let data = result as? Data else {
            throw KeychainError(status: status)
        }
        return data
    }

    public func write(_ data: Data, service: String, account: String) throws {
        var query = baseQuery(service: service)
        query[kSecAttrAccount as String] = account
        let updateStatus = SecItemUpdate(query as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if updateStatus == errSecSuccess {
            return
        }
        guard updateStatus == errSecItemNotFound else {
            throw KeychainError(status: updateStatus)
        }
        query[kSecValueData as String] = data
        let addStatus = SecItemAdd(query as CFDictionary, nil)
        guard addStatus == errSecSuccess else {
            throw KeychainError(status: addStatus)
        }
    }

    public func delete(service: String) throws {
        let status = SecItemDelete(baseQuery(service: service) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeychainError(status: status)
        }
    }

    private func baseQuery(service: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccessGroup as String: accessGroup,
            kSecUseDataProtectionKeychain as String: true,
        ]
    }
}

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
