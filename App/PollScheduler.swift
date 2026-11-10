import Foundation

/// When to call `poll_once` (spec 2611.0007, Polling 1–3, 11, 12): one at a time, on a schedule
/// that counts from the start of the previous poll, plus immediate polls on demand.
@MainActor
final class PollScheduler {
    static let defaultInterval = 30
    static let intervalRange = 10...600

    private let sleeper: Sleeper
    private(set) var interval: Int
    private var active = false
    private var nextDue: Date?
    private var lastStart: Date?
    private var timer: Task<Void, Never>?
    private var inFlight: Task<Void, Never>?
    private var pendingImmediate = false

    /// One poll; set by the owner.
    var poll: () async -> Void = {}
    /// Whether a coalesced immediate poll may still run when the previous poll ends.
    var mayRunPending: () -> Bool = { false }

    init(sleeper: Sleeper, interval: Int) {
        self.sleeper = sleeper
        self.interval = Self.clamp(interval)
    }

    static func clamp(_ seconds: Int) -> Int {
        min(max(seconds, intervalRange.lowerBound), intervalRange.upperBound)
    }

    var isPolling: Bool {
        inFlight != nil
    }

    /// Starts the schedule: the previous poll's start plus the interval, or now plus the interval
    /// when there was no poll yet.
    func activate() {
        guard !active else { return }
        active = true
        nextDue = (lastStart ?? sleeper.now).addingTimeInterval(Double(interval))
        arm()
    }

    func deactivate() {
        active = false
        timer?.cancel()
        timer = nil
        pendingImmediate = false
    }

    /// The next scheduled poll is the change time plus the new interval.
    func setInterval(_ seconds: Int) {
        interval = Self.clamp(seconds)
        nextDue = sleeper.now.addingTimeInterval(Double(interval))
        if active {
            arm()
        }
    }

    /// Polls now unless a poll is running; then nothing happens (no queue).
    @discardableResult
    func pollNow() -> Task<Void, Never>? {
        inFlight == nil ? run() : nil
    }

    /// Polls now, or right after the running poll; several requests become one.
    func pollSoon() {
        if inFlight == nil {
            run()
        } else {
            pendingImmediate = true
        }
    }

    func waitForInFlight() async {
        await inFlight?.value
    }

    @discardableResult
    private func run() -> Task<Void, Never> {
        let start = sleeper.now
        lastStart = start
        nextDue = start.addingTimeInterval(Double(interval))
        if active {
            arm()
        }
        let task = Task { [weak self] in
            await self?.poll()
            self?.finish()
        }
        inFlight = task
        return task
    }

    private func finish() {
        inFlight = nil
        if pendingImmediate {
            pendingImmediate = false
            if mayRunPending() {
                run()
            }
        }
    }

    private func arm() {
        timer?.cancel()
        guard let due = nextDue else { return }
        let sleeper = sleeper
        timer = Task { [weak self] in
            do {
                try await sleeper.sleep(seconds: max(0, due.timeIntervalSince(sleeper.now)))
            } catch {
                return
            }
            guard !Task.isCancelled else { return }
            self?.fire(due)
        }
    }

    /// A due time that finds a poll still running is skipped.
    private func fire(_ due: Date) {
        guard active else { return }
        if inFlight != nil {
            nextDue = due.addingTimeInterval(Double(interval))
            arm()
        } else {
            run()
        }
    }
}
