import FileProvider
import Shared

/// Registers and removes only the "spike" domain; other domains are never touched.
enum SpikeDomain {
    static func register() async throws {
        if try await existing() == nil {
            try await NSFileProviderManager.add(
                NSFileProviderDomain(identifier: SpikeIdentifiers.domain, displayName: SpikeIdentifiers.domainDisplayName)
            )
        }
    }

    static func unregister() async throws {
        if let domain = try await existing() {
            try await NSFileProviderManager.remove(domain)
        }
    }

    /// The folder the system created for the registered domain; macOS chooses its name.
    /// Returns nil when the domain is not registered.
    static func userVisibleRoot() async throws -> URL? {
        guard let domain = try await existing() else {
            return nil
        }
        guard let manager = NSFileProviderManager(for: domain) else {
            throw NSFileProviderError(.providerNotFound)
        }
        return try await manager.getUserVisibleURL(for: .rootContainer)
    }

    private static func existing() async throws -> NSFileProviderDomain? {
        try await NSFileProviderManager.domains().first { $0.identifier == SpikeIdentifiers.domain }
    }
}
