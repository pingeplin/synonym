import Foundation
import Shared

/// The `fileproviderd` operations of the HostApp: registration and removal run one at a time.
@MainActor
final class DomainOperations {
    private let domains: DomainManaging
    private let log: HostLogging
    private let registrar: DomainRegistrar
    private var tail: Task<Void, Never>?

    init(domains: DomainManaging, probe: FolderProbe, sleeper: Sleeper, log: HostLogging) {
        self.domains = domains
        self.log = log
        registrar = DomainRegistrar(domains: domains, probe: probe, sleeper: sleeper, log: log)
    }

    func register(resume: Bool) async -> DomainRegistrar.RegisterOutcome {
        await serialized { [registrar] in
            resume
                ? await registrar.resumeAfterEnable(Identifiers.domainID)
                : await registrar.register(Identifiers.domainID, displayName: Identifiers.domainDisplayName)
        }
    }

    func remove() async -> DomainRegistrar.RemoveOutcome {
        await serialized { [registrar] in
            await registrar.remove(Identifiers.domainID, displayName: Identifiers.domainDisplayName)
        }
    }

    func removeSpikeIfListed() async {
        guard let ids = try? await domains.domainIDs(), ids.contains(Identifiers.spikeDomainID) else {
            return
        }
        let outcome = await serialized { [registrar] in
            await registrar.remove(Identifiers.spikeDomainID, displayName: Identifiers.spikeDomainDisplayName)
        }
        if case .failed = outcome {
            log.warn("the old spike domain was not removed")
        }
    }

    func signalWorkingSet() async {
        do {
            try await domains.signalWorkingSet(Identifiers.domainID)
        } catch {
            log.info("signalEnumerator failed: \(reasonName(error))")
        }
    }

    /// One `fileproviderd` operation at a time (lesson 7).
    private func serialized<T>(_ operation: @escaping @MainActor () async -> T) async -> T {
        let previous = tail
        let task = Task { @MainActor () -> T in
            await previous?.value
            return await operation()
        }
        tail = Task { _ = await task.value }
        return await task.value
    }
}
