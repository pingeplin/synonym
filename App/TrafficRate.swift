import Foundation

/// One read of the traffic totals and when it happened.
struct TrafficSample: Equatable {
    let totals: TrafficTotals
    let at: Date
}

/// Bytes per second in each direction between two samples (spec 2611.0007, "Menu shows download and upload rates").
struct TrafficRate: Equatable {
    let up: UInt64
    let down: UInt64

    /// nil when `later` is not after `earlier`. A total that became smaller gives 0 for that
    /// direction. Fractions are dropped.
    static func between(_ earlier: TrafficSample, _ later: TrafficSample) -> TrafficRate? {
        let seconds = later.at.timeIntervalSince(earlier.at)
        guard seconds > 0 else { return nil }
        return TrafficRate(
            up: perSecond(from: earlier.totals.up, to: later.totals.up, seconds: seconds),
            down: perSecond(from: earlier.totals.down, to: later.totals.down, seconds: seconds)
        )
    }

    private static func perSecond(from earlier: UInt64, to later: UInt64, seconds: Double) -> UInt64 {
        guard later > earlier else { return 0 }
        let rate = (Double(later - earlier) / seconds).rounded(.down)
        return rate < Double(UInt64.max) ? UInt64(rate) : .max
    }
}

/// The menu's text for a rate. It does not depend on the system language.
enum TrafficRateText {
    static let unknown = "\u{2014}"

    /// `下載：<rate>　上傳：<rate>`; both rates are `—` without a rate.
    static func line(_ rate: TrafficRate?) -> String {
        let down = rate.map { text(bytesPerSecond: $0.down) } ?? unknown
        let up = rate.map { text(bytesPerSecond: $0.up) } ?? unknown
        return "下載：\(down)\u{3000}上傳：\(up)"
    }

    /// Whole KB/s below 1000 KB/s, otherwise MB/s with one decimal; 1 KB = 1000 bytes.
    static func text(bytesPerSecond: UInt64) -> String {
        let kilobytes = rounded(bytesPerSecond, per: 1_000)
        guard kilobytes >= 1_000 else { return "\(kilobytes) KB/s" }
        let tenths = rounded(bytesPerSecond, per: 100_000)
        return "\(tenths / 10).\(tenths % 10) MB/s"
    }

    /// `value / unit` rounded to the nearest whole number; a half rounds up.
    private static func rounded(_ value: UInt64, per unit: UInt64) -> UInt64 {
        value / unit + (value % unit >= unit / 2 ? 1 : 0)
    }
}
