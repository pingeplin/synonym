import Foundation
import Shared

/// Pausing the sync (design 2611.0009): the choice is stored in `AccountConfig.syncPaused`, and
/// the domain is disconnected while it is true. A system call that fails puts the stored choice
/// back, so the choice and the domain agree.
@MainActor
struct SyncPause {
    /// What the system may show for the disconnected domain.
    static let reason = "同步已暫停"

    let records: AccountRecords
    let domainOps: DomainOperations
    let log: HostLogging

    var isStored: Bool {
        records.accounts.loadConfig()?.syncPaused ?? false
    }

    /// False when the choice cannot be saved; nothing changed then.
    func store(_ paused: Bool) -> Bool {
        do {
            return try records.updateConfig { $0.syncPaused = paused } != nil
        } catch {
            log.warn("cannot save the pause choice: \(reasonName(error))")
            return false
        }
    }

    /// False when the domain stays connected; the stored choice is then false.
    func disconnect() async -> Bool {
        do {
            try await domainOps.disconnect(reason: Self.reason)
            return true
        } catch {
            log.warn("disconnect failed: \(reasonName(error))")
            _ = store(false)
            return false
        }
    }

    /// False when the domain stays disconnected; the stored choice is then true.
    func reconnect() async -> Bool {
        do {
            try await domainOps.reconnect()
            return true
        } catch {
            log.warn("reconnect failed: \(reasonName(error))")
            _ = store(true)
            return false
        }
    }
}
