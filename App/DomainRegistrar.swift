import Foundation

/// Adds and removes a domain with bounded retries, and confirms the result: after an install or
/// update `add` can fail with -2001 or the folder cannot be read yet, and a `remove` that
/// succeeds may leave the domain behind (docs/research/fileprovider-rust.md, lessons 5 and 6).
@MainActor
final class DomainRegistrar {
    static let interval = 5
    static let limit = 120
    static let maxRecoveries = 2
    static let providerNotFound = -2001

    enum RegisterOutcome: Equatable {
        case ready(RegisterReport)
        case needsEnable(RegisterReport)
        case failed(RegisterReport)
    }

    struct RemoveFailure: Equatable {
        let recoveries: Int
        let waited: Int
        let listed: Bool
        let folder: Bool
    }

    enum RemoveOutcome: Equatable {
        case removed(RemoveReport)
        case failed(RemoveFailure)
    }

    private let domains: DomainManaging
    private let probe: FolderProbe
    private let sleeper: Sleeper
    private let log: HostLogging

    init(domains: DomainManaging, probe: FolderProbe, sleeper: Sleeper, log: HostLogging) {
        self.domains = domains
        self.probe = probe
        self.sleeper = sleeper
        self.log = log
    }

    /// Adds the domain, retrying -2001 every 5 seconds, then waits until its folder can be listed.
    /// Stops when the next wait would pass 120 seconds from the start.
    func register(_ id: String, displayName: String) async -> RegisterOutcome {
        let deadline = Deadline(start: sleeper.now)
        var retries = 0
        var waited = 0
        while true {
            do {
                try await domains.add(id, displayName: displayName)
                break
            } catch where (error as NSError).code == Self.providerNotFound {
                guard await wait(within: deadline) else {
                    return finish(.failed(RegisterReport(retries: retries, waited: waited)), id)
                }
                waited += Self.interval
                try? await domains.remove(id)
                retries += 1
            } catch {
                log.warn("add \(id) failed: \(reasonName(error))")
                return finish(.failed(RegisterReport(retries: retries, waited: waited)), id)
            }
        }
        return await confirm(id, retries: retries, waited: waited, deadline: deadline)
    }

    /// Continues after the user enabled the domain, with a new 120 seconds and without `add`.
    func resumeAfterEnable(_ id: String) async -> RegisterOutcome {
        await confirm(id, retries: 0, waited: 0, deadline: Deadline(start: sleeper.now))
    }

    private func confirm(_ id: String, retries: Int, waited: Int, deadline: Deadline) async -> RegisterOutcome {
        var waited = waited
        while true {
            let enabled = try? await domains.isUserEnabled(id)
            if enabled == false {
                return finish(.needsEnable(RegisterReport(retries: retries, waited: waited)), id)
            }
            if enabled == true, let url = try? await domains.userVisibleURL(id), probe.isListable(url) {
                return finish(.ready(RegisterReport(retries: retries, waited: waited)), id)
            }
            guard await wait(within: deadline) else {
                return finish(.failed(RegisterReport(retries: retries, waited: waited)), id)
            }
            waited += Self.interval
        }
    }

    private func finish(_ outcome: RegisterOutcome, _ id: String) -> RegisterOutcome {
        switch outcome {
        case .ready(let r): log.info("register \(id): ready retries=\(r.retries) waited=\(r.waited)")
        case .needsEnable(let r): log.info("register \(id): user-disabled retries=\(r.retries) waited=\(r.waited)")
        case .failed(let r): log.warn("register \(id): failed retries=\(r.retries) waited=\(r.waited)")
        }
        return outcome
    }

    /// Removes the domain and confirms it left both the domain list and the disk. A stuck removal
    /// is recovered by adding and removing it again, at most twice.
    func remove(_ id: String, displayName: String) async -> RemoveOutcome {
        let folder = try? await domains.userVisibleURL(id)
        do {
            try await domains.remove(id)
        } catch {
            log.info("remove \(id): \(reasonName(error))")
        }
        var recoveries = 0
        var waited = 0
        while true {
            let (gone, round) = await waitUntilGone(id, folder: folder)
            waited += round
            if gone {
                log.info("remove \(id): recoveries=\(recoveries) waited=\(waited)")
                return .removed(RemoveReport(recoveries: recoveries, waited: waited))
            }
            if recoveries == Self.maxRecoveries {
                let listed = (try? await domains.domainIDs())?.contains(id) ?? true
                let present = folder.map(probe.exists) ?? false
                log.warn("remove \(id) failed: recoveries=\(recoveries) waited=\(waited) listed=\(listed) folder=\(present)")
                return .failed(RemoveFailure(recoveries: recoveries, waited: waited, listed: listed, folder: present))
            }
            recoveries += 1
            try? await domains.add(id, displayName: displayName)
            try? await domains.remove(id)
        }
    }

    private func waitUntilGone(_ id: String, folder: URL?) async -> (Bool, Int) {
        let deadline = Deadline(start: sleeper.now)
        var waited = 0
        while true {
            if await isGone(id, folder: folder) {
                return (true, waited)
            }
            guard await wait(within: deadline) else {
                return (false, waited)
            }
            waited += Self.interval
        }
    }

    /// Both conditions: `remove` returning does not mean the folder is gone.
    private func isGone(_ id: String, folder: URL?) async -> Bool {
        guard let ids = try? await domains.domainIDs(), !ids.contains(id) else {
            return false
        }
        return folder.map { !probe.exists($0) } ?? true
    }

    /// Waits one interval unless that would pass the limit; false when it did not wait.
    private func wait(within deadline: Deadline) async -> Bool {
        let elapsed = sleeper.now.timeIntervalSince(deadline.start)
        guard elapsed + Double(Self.interval) <= Double(Self.limit) else {
            return false
        }
        do {
            try await sleeper.sleep(seconds: Double(Self.interval))
            return true
        } catch {
            return false
        }
    }

    private struct Deadline {
        let start: Date
    }
}
