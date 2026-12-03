import Shared
import XCTest

final class FakeKeychain: KeychainAccess, @unchecked Sendable {
    var items: [String: [String: Data]] = [:]

    func read(service: String, account: String) throws -> Data? {
        items[service]?[account]
    }

    func write(_ data: Data, service: String, account: String) throws {
        items[service, default: [:]][account] = data
    }

    func delete(service: String) throws {
        items[service] = nil
    }

    private(set) var accessibilityUpdates: [String] = []

    func updateAccessibility(service: String) throws {
        accessibilityUpdates.append(service)
    }
}

final class AccountStoreTests: XCTestCase {
    private var suiteName = ""
    private var defaults: UserDefaults!
    private var keychain: FakeKeychain!
    private var store: AccountStore!

    override func setUp() {
        suiteName = "tech.radiw.synonym.tests.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)
        keychain = FakeKeychain()
        store = AccountStore(defaults: defaults, keychain: keychain)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suiteName)
    }

    func testX8ConfigRoundTrips() throws {
        let configs = [
            AccountConfig(target: .quickConnect(id: "qc"), account: "me", relayChoice: .allow, pollIntervalSeconds: 60),
            AccountConfig(target: .direct(host: "nas.local", port: 8443, trustedSha256: String(repeating: "0f", count: 32)), account: "me", relayChoice: .deny),
            AccountConfig(target: .direct(host: "nas.local", port: 5001, trustedSha256: nil), account: "me", relayChoice: .ask),
        ]

        for config in configs {
            try store.saveConfig(config)
            XCTAssertEqual(store.loadConfig(), config)
        }
        store.clearConfig()
        XCTAssertNil(store.loadConfig())
    }

    func testH70AConfigStoredBeforeThePauseChoiceIsNotPaused() throws {
        let stored = #"{"target":{"kind":"direct","host":"nas.local","port":8443},"account":"me","relayChoice":"deny","pollIntervalSeconds":60}"#
        defaults.set(Data(stored.utf8), forKey: "account-config")

        let loaded = try XCTUnwrap(store.loadConfig())

        XCTAssertEqual(loaded, AccountConfig(
            target: .direct(host: "nas.local", port: 8443, trustedSha256: nil), account: "me", relayChoice: .deny,
            pollIntervalSeconds: 60, syncPaused: false
        ))
        XCTAssertFalse(loaded.syncPaused)
    }

    func testH70ThePauseChoiceRoundTrips() throws {
        var config = AccountConfig(target: .quickConnect(id: "qc"), account: "me", relayChoice: .ask)
        let byDefault = config.syncPaused
        config.syncPaused = true

        try store.saveConfig(config)

        XCTAssertFalse(byDefault)
        XCTAssertEqual(store.loadConfig()?.syncPaused, true)
        XCTAssertEqual(store.loadConfig(), config)
    }

    func testX8SecretsRoundTripThroughTheKeychainOnly() throws {
        let secrets = Secrets(password: "pw-SENTINEL", deviceName: "Synonym", did: "did-SENTINEL")

        try store.saveSecrets(secrets, account: "me")

        XCTAssertEqual(try store.loadSecrets(account: "me"), secrets)
        XCTAssertNil(try store.loadSecrets(account: "someone-else"))
        let stored = keychain.items[Identifiers.keychainService]?["me"].map { String(decoding: $0, as: UTF8.self) } ?? ""
        XCTAssertTrue(stored.contains("SENTINEL"))
        for value in defaults.dictionaryRepresentation().values {
            XCTAssertFalse("\(value)".contains("SENTINEL"))
            if let data = value as? Data {
                XCTAssertFalse(String(decoding: data, as: UTF8.self).contains("SENTINEL"))
            }
        }
    }

    func testX8DeletedSecretsAreGone() throws {
        try store.saveSecrets(Secrets(password: "pw", deviceName: nil, did: nil), account: "me")

        try store.deleteSecrets()

        XCTAssertNil(try store.loadSecrets(account: "me"))
    }

    func testX8PendingAttentionRoundTrips() {
        let values: [PendingAttention] = [
            .relayConsent,
            .certificateUntrusted(sha256: "aa"),
            .certificateChanged(expected: "aa", actual: "bb"),
        ]

        for value in values {
            store.savePendingAttention(value)
            XCTAssertEqual(store.loadPendingAttention(), value)
        }
        store.clearPendingAttention()
        XCTAssertNil(store.loadPendingAttention())
    }

    func testUpdatingTheAccessibilityTouchesOnlyTheAccountService() throws {
        try store.updateSecretsAccessibility()

        XCTAssertEqual(keychain.accessibilityUpdates, [Identifiers.keychainService])
    }
}
