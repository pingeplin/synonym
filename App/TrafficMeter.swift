import Foundation

/// Reads the traffic totals once a second while it runs and reports the rate between two
/// reads (spec 2611.0007, "Menu shows download and upload rates"). It does not wake up while stopped.
@MainActor
final class TrafficMeter {
    static let interval = 1.0

    private let traffic: TrafficCounting
    private let sleeper: Sleeper
    private var sampling: Task<Void, Never>?

    /// Each new rate; set by the owner.
    var rateChanged: (TrafficRate) -> Void = { _ in }

    init(traffic: TrafficCounting, sleeper: Sleeper) {
        self.traffic = traffic
        self.sleeper = sleeper
    }

    /// Reads once now, then once every interval. Nothing happens while it already runs.
    func start() {
        guard sampling == nil else { return }
        let first = sample()
        let sleeper = sleeper
        sampling = Task { [weak self] in
            var previous = first
            while true {
                do {
                    try await sleeper.sleep(seconds: Self.interval)
                } catch {
                    return
                }
                guard !Task.isCancelled, let self else { return }
                let next = self.sample()
                if let rate = TrafficRate.between(previous, next) {
                    self.rateChanged(rate)
                }
                previous = next
            }
        }
    }

    /// The reads so far are dropped; the next `start` begins again.
    func stop() {
        sampling?.cancel()
        sampling = nil
    }

    private func sample() -> TrafficSample {
        TrafficSample(totals: traffic.totals, at: sleeper.now)
    }
}
