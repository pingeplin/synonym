/// The size of a transfer as text: 1 KB = 1000 bytes, whole KB, one decimal for MB and GB
/// (spec 2611.0007, "Transfer size text uses decimal units"). It does not depend on the system language.
enum TransferSize {
    private enum Unit: UInt64 {
        case bytes = 1
        case kilobytes = 1_000
        case megabytes = 1_000_000
        case gigabytes = 1_000_000_000

        var name: String {
            switch self {
            case .bytes: "B"
            case .kilobytes: "KB"
            case .megabytes: "MB"
            case .gigabytes: "GB"
            }
        }

        private var hasDecimal: Bool {
            self == .megabytes || self == .gigabytes
        }

        /// The largest unit in which the rounded number is below 1000.
        init(for bytes: UInt64) {
            if bytes < 1_000 {
                self = .bytes
            } else if TransferSize.rounded(bytes, per: 1_000) < 1_000 {
                self = .kilobytes
            } else if TransferSize.rounded(bytes, per: 100_000) < 10_000 {
                self = .megabytes
            } else {
                self = .gigabytes
            }
        }

        func number(_ bytes: UInt64) -> String {
            guard hasDecimal else { return "\(TransferSize.rounded(bytes, per: rawValue))" }
            let tenths = TransferSize.rounded(bytes, per: rawValue / 10)
            return "\(tenths / 10).\(tenths % 10)"
        }
    }

    static let unknown = "\u{2014}"

    static func text(bytes: UInt64) -> String {
        let unit = Unit(for: bytes)
        return "\(unit.number(bytes)) \(unit.name)"
    }

    /// `done / total` with the unit of `total` written once; `—` without a total.
    static func pair(done: UInt64, total: UInt64) -> String {
        guard total > 0 else { return unknown }
        let unit = Unit(for: total)
        return "\(unit.number(done)) / \(unit.number(total)) \(unit.name)"
    }

    /// `value / unit` rounded to the nearest whole number; a half rounds up.
    private static func rounded(_ value: UInt64, per unit: UInt64) -> UInt64 {
        value / unit + (value % unit >= (unit + 1) / 2 ? 1 : 0)
    }
}
