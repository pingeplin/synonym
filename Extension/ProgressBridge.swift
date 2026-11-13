import Foundation
import Shared
import os

/// Forwards `SynCore` transfer progress to the `Progress` returned to File Provider.
final class ProgressBridge: ProgressSink, @unchecked Sendable {
    private let progress: Progress

    init(_ progress: Progress) {
        self.progress = progress
    }

    func update(done: UInt64, total: UInt64) {
        progress.totalUnitCount = Int64(clamping: total)
        progress.completedUnitCount = Int64(clamping: done)
    }
}

/// The newest byte counts of one transfer. The core writes from its own threads; the activity
/// recorder reads when it writes `activity.json`.
final class ProgressTally: Sendable {
    private let counts = OSAllocatedUnfairLock(initialState: (done: UInt64(0), total: UInt64(0)))

    var current: (done: UInt64, total: UInt64) {
        counts.withLock { $0 }
    }

    func set(done: UInt64, total: UInt64) {
        counts.withLock { $0 = (done, total) }
    }
}

/// Keeps the newest progress in a `ProgressTally`, then forwards it.
final class TallyingProgressSink: ProgressSink {
    private let tally: ProgressTally
    private let inner: ProgressSink

    init(tally: ProgressTally, inner: ProgressSink) {
        self.tally = tally
        self.inner = inner
    }

    func update(done: UInt64, total: UInt64) {
        tally.set(done: done, total: total)
        inner.update(done: done, total: total)
    }
}

extension Progress {
    /// A progress whose cancellation cancels `token`: UniFFI does not pass Swift task
    /// cancellation to Rust.
    static func cancelling(_ token: CancelToken) -> Progress {
        let progress = Progress(totalUnitCount: 1)
        progress.cancellationHandler = { token.cancel() }
        return progress
    }
}
