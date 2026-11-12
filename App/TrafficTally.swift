import Foundation

/// The byte totals of every session of one relay. Safe from any thread.
final class TrafficTally: @unchecked Sendable {
    private let lock = NSLock()
    private var counted = TrafficTotals(up: 0, down: 0)

    var totals: TrafficTotals {
        lock.withLock { counted }
    }

    func addUp(_ bytes: Int) {
        lock.withLock { counted.up += UInt64(bytes) }
    }

    func addDown(_ bytes: Int) {
        lock.withLock { counted.down += UInt64(bytes) }
    }
}
