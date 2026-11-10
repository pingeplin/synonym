import Foundation
import Shared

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

extension Progress {
    /// A progress whose cancellation cancels `token`: UniFFI does not pass Swift task
    /// cancellation to Rust.
    static func cancelling(_ token: CancelToken) -> Progress {
        let progress = Progress(totalUnitCount: 1)
        progress.cancellationHandler = { token.cancel() }
        return progress
    }
}
