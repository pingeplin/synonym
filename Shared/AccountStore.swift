import Foundation

/// What the HostApp and the extension share outside the keychain. No password or `did`.
public struct AccountConfig: Codable, Equatable, Sendable {
    public static let defaultPollInterval = 30

    public var target: ConnectTarget
    public var account: String
    public var relayChoice: RelayChoice
    public var pollIntervalSeconds: Int
    /// The user paused the sync. The HostApp disconnects the domain again at each launch.
    public var syncPaused: Bool

    public init(
        target: ConnectTarget, account: String, relayChoice: RelayChoice,
        pollIntervalSeconds: Int = defaultPollInterval, syncPaused: Bool = false
    ) {
        self.target = target
        self.account = account
        self.relayChoice = relayChoice
        self.pollIntervalSeconds = pollIntervalSeconds
        self.syncPaused = syncPaused
    }

    /// A configuration stored before `syncPaused` existed has no such key: not paused.
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        target = try values.decode(ConnectTarget.self, forKey: .target)
        account = try values.decode(String.self, forKey: .account)
        relayChoice = try values.decode(RelayChoice.self, forKey: .relayChoice)
        pollIntervalSeconds = try values.decode(Int.self, forKey: .pollIntervalSeconds)
        syncPaused = try values.decodeIfPresent(Bool.self, forKey: .syncPaused) ?? false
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

    /// What the HostApp must ask the user about; nil for every other error.
    public init?(_ error: CoreError) {
        switch error {
        case .RelayConsentRequired: self = .relayConsent
        case .CertificateUntrusted(let sha256): self = .certificateUntrusted(sha256: sha256)
        case .CertificateChanged(let expected, let actual): self = .certificateChanged(expected: expected, actual: actual)
        default: return nil
        }
    }
}

public protocol AccountConfigStoring: Sendable {
    func loadConfig() -> AccountConfig?
    func saveConfig(_ config: AccountConfig) throws
    func clearConfig()
}

public protocol AccountSecretsStoring: Sendable {
    func loadSecrets(account: String) throws -> Secrets?
    func saveSecrets(_ secrets: Secrets, account: String) throws
    /// Deletes the secrets of every account.
    func deleteSecrets() throws
    /// Moves secrets saved by an older version to the current keychain accessibility.
    func updateSecretsAccessibility() throws
}

public protocol PendingAttentionStoring: Sendable {
    func loadPendingAttention() -> PendingAttention?
    func savePendingAttention(_ attention: PendingAttention)
    func clearPendingAttention()
}

public protocol AccountStoring: AccountConfigStoring, AccountSecretsStoring, PendingAttentionStoring {}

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

    public func updateSecretsAccessibility() throws {
        try keychain.updateAccessibility(service: Identifiers.keychainService)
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
