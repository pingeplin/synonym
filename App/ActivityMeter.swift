import Foundation
import Shared

/// Reads `activity.json` once a second while it runs, and once on demand (spec 2611.0007,
/// "Activity file is read on polls and ticks"). It does not wake up while stopped.
@MainActor
final class ActivityMeter {
    static let interval = 1.0

    private let activity: ActivityReading
    private let sleeper: Sleeper
    private var sampling: Task<Void, Never>?

    /// Each read: the file, and what to show of it at the time of the read. Set by the owner.
    var changed: (ActivitySnapshot?, ActivityDigest) -> Void = { _, _ in }

    init(activity: ActivityReading, sleeper: Sleeper) {
        self.activity = activity
        self.sleeper = sleeper
    }

    /// Reads once now, then once every interval. Nothing happens while it already runs.
    func start() {
        guard sampling == nil else { return }
        read()
        let sleeper = sleeper
        sampling = Task { [weak self] in
            while true {
                do {
                    try await sleeper.sleep(seconds: Self.interval)
                } catch {
                    return
                }
                guard !Task.isCancelled, let self else { return }
                self.read()
            }
        }
    }

    func stop() {
        sampling?.cancel()
        sampling = nil
    }

    @discardableResult
    func read() -> ActivityDigest {
        let snapshot = activity.read()
        let digest = ActivityDigest(snapshot: snapshot, now: sleeper.unixMilliseconds)
        changed(snapshot, digest)
        return digest
    }
}
