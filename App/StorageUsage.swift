import Shared

/// A size in megabytes as text: binary steps, MB / GB / TB, at most one decimal (spec 2611.0007,
/// "Storage size text uses binary units").
enum StorageSize {
    private static let step: UInt64 = 1024

    static func text(megabytes: UInt64) -> String {
        if megabytes < step {
            return "\(megabytes) MB"
        }
        let gigabyteTenths = tenths(megabytes, per: step)
        if gigabyteTenths < step * 10 {
            return text(tenths: gigabyteTenths, unit: "GB")
        }
        return text(tenths: tenths(megabytes, per: step * step), unit: "TB")
    }

    /// `megabytes / unit` in tenths, rounded half up.
    private static func tenths(_ megabytes: UInt64, per unit: UInt64) -> UInt64 {
        megabytes / unit * 10 + (megabytes % unit * 10 + unit / 2) / unit
    }

    private static func text(tenths: UInt64, unit: String) -> String {
        let (whole, tenth) = tenths.quotientAndRemainder(dividingBy: 10)
        return tenth == 0 ? "\(whole) \(unit)" : "\(whole).\(tenth) \(unit)"
    }
}

/// What the 「NAS 空間」 row of the 帳號 tab shows for one quota answer (spec 2611.0007,
/// "Storage row shows quota and usage").
struct StorageUsage: Equatable {
    static let title = "NAS 空間"

    let quotaMb: UInt64
    let usedMb: UInt64

    /// The filled part of the bar; nil without a quota, where the row has no bar.
    var fraction: Double? {
        guard quotaMb > 0 else { return nil }
        return min(1, Double(usedMb) / Double(quotaMb))
    }

    var text: String {
        if quotaMb > 0 {
            return "已使用 \(StorageSize.text(megabytes: usedMb))，共 \(StorageSize.text(megabytes: quotaMb))"
        }
        // The NAS is not known to report the usage without a quota, so 0 is not shown as measured.
        return usedMb > 0 ? "已使用 \(StorageSize.text(megabytes: usedMb))" : "沒有設定配額"
    }

    var note: String {
        quotaMb > 0 ? "這是 NAS 的管理員給這個帳號的配額。" : "NAS 的管理員沒有限制這個帳號的空間。"
    }
}

extension StorageUsage {
    init(_ quota: StorageQuota) {
        self.init(quotaMb: quota.quotaMb, usedMb: quota.usedMb)
    }
}
