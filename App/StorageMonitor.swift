import Foundation
import Shared

/// When to read the storage quota (spec 2611.0007, "Storage is read after polls once per window" to
/// "Command-line actions do not read storage"): one read at a time, outside the poll, and after a
/// poll only when the previous read started at least `minimumInterval` ago.
@MainActor
final class StorageMonitor {
    static let minimumInterval = 600.0

    private let sleeper: Sleeper
    private let log: HostLogging
    private var lastStart: Date?
    private var isReading = false
    private var generation = 0

    /// The row's new content; set by the owner. A failed read does not call it.
    var changed: (StorageUsage?) -> Void = { _ in }

    init(sleeper: Sleeper, log: HostLogging) {
        self.sleeper = sleeper
        self.log = log
    }

    func refreshIfDue(_ core: CoreFacade) {
        if let lastStart, sleeper.now.timeIntervalSince(lastStart) < Self.minimumInterval {
            return
        }
        refresh(core)
    }

    func refresh(_ core: CoreFacade) {
        guard !isReading else { return }
        isReading = true
        lastStart = sleeper.now
        let generation = generation
        Task { [weak self] in
            await self?.read(core, generation: generation)
        }
    }

    /// The account or its core is gone: the row empties, and a read that still runs is dropped.
    /// A read that has not called the core yet never calls it, because that core is shutting down.
    func reset() {
        generation += 1
        lastStart = nil
        isReading = false
        changed(nil)
    }

    private func read(_ core: CoreFacade, generation: Int) async {
        guard generation == self.generation else { return }
        let result: Result<StorageQuota?, Error>
        do {
            result = .success(try await core.storageQuota())
        } catch {
            result = .failure(error)
        }
        guard generation == self.generation else { return }
        isReading = false
        switch result {
        case .success(let quota):
            changed(quota.map(StorageUsage.init))
        case .failure(let error):
            log.info("storage quota failed: \(reasonName(error))")
        }
    }
}
