import Foundation
import Security

public protocol KeychainAccess: Sendable {
    func read(service: String, account: String) throws -> Data?
    func write(_ data: Data, service: String, account: String) throws
    /// Deletes every item of `service`; succeeds when there is none.
    func delete(service: String) throws
    /// Gives every item of `service` the current accessibility; succeeds when there is none.
    func updateAccessibility(service: String) throws
}

public struct KeychainError: Error, CustomStringConvertible {
    public let status: OSStatus

    public init(status: OSStatus) {
        self.status = status
    }

    /// The keychain is locked: the same read can succeed after the user unlocks the Mac.
    public var isLocked: Bool {
        status == errSecInteractionNotAllowed
    }

    public var description: String {
        "keychain status \(status)"
    }
}

/// Generic passwords in the data-protection keychain, shared through an access group. Items stay
/// readable after the first unlock, so a login item can read them while the screen is locked.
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
        let attributes: [String: Any] = [kSecValueData as String: data, kSecAttrAccessible as String: Self.accessibility]
        let updateStatus = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if updateStatus == errSecSuccess {
            return
        }
        guard updateStatus == errSecItemNotFound else {
            throw KeychainError(status: updateStatus)
        }
        query[kSecValueData as String] = data
        query[kSecAttrAccessible as String] = Self.accessibility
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

    public func updateAccessibility(service: String) throws {
        let attributes = [kSecAttrAccessible as String: Self.accessibility]
        let status = SecItemUpdate(baseQuery(service: service) as CFDictionary, attributes as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeychainError(status: status)
        }
    }

    private static let accessibility = kSecAttrAccessibleAfterFirstUnlock

    private func baseQuery(service: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccessGroup as String: accessGroup,
            kSecUseDataProtectionKeychain as String: true,
        ]
    }
}
