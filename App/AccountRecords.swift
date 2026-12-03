import Foundation
import Shared

/// Writes the stored account: the secrets and the configuration as one unit, and changes of the
/// configuration.
@MainActor
struct AccountRecords {
    let accounts: AccountConfigStoring & AccountSecretsStoring
    let log: HostLogging

    /// The secrets, then the configuration. When the configuration cannot be saved, the secrets
    /// are deleted again and the configuration error is thrown.
    func save(_ secrets: Secrets, _ config: AccountConfig) throws {
        try accounts.saveSecrets(secrets, account: config.account)
        do {
            try accounts.saveConfig(config)
        } catch {
            do {
                try accounts.deleteSecrets()
            } catch {
                log.warn("cannot delete the keychain item after a failed sign-in: \(reasonName(error))")
            }
            throw error
        }
    }

    /// Loads, changes and saves the configuration; nil without a stored configuration.
    @discardableResult
    func updateConfig(_ change: (inout AccountConfig) -> Void) throws -> AccountConfig? {
        guard var config = accounts.loadConfig() else { return nil }
        change(&config)
        try accounts.saveConfig(config)
        return config
    }

    /// The stored configuration and its secrets; nil when either is missing. Throws when the
    /// keychain cannot be read, for example while it is locked.
    static func storedCredentials(_ accounts: AccountConfigStoring & AccountSecretsStoring) throws -> (config: AccountConfig, secrets: Secrets)? {
        guard let config = accounts.loadConfig(),
              let secrets = try accounts.loadSecrets(account: config.account)
        else {
            return nil
        }
        return (config, secrets)
    }
}
