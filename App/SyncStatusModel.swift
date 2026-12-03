import Foundation
import Shared

/// The round sign at the start of a transfer row.
enum TransferSign: Equatable {
    case download, upload, failed, completed

    var accessibilityLabel: String {
        switch self {
        case .download: "下載"
        case .upload: "上傳"
        case .failed: "失敗"
        case .completed: "已完成"
        }
    }
}

/// The sum of the running transfers, below the title.
struct SyncProgress: Equatable {
    let fraction: Double
    let sizeText: String
    let rateText: String
}

/// One running transfer in the menu (spec 2611.0007, "Active transfer row shows progress").
struct ActiveTransferRow: Equatable, Identifiable {
    let id: String
    let sign: TransferSign
    /// User data: shown, never logged.
    let name: String
    let fraction: Double
    let detail: String
    let percent: String?

    init(_ transfer: TransferRecord) {
        id = transfer.id
        sign = transfer.direction == .download ? .download : .upload
        name = transfer.name
        fraction = TransferFraction.of(done: transfer.doneBytes, total: transfer.totalBytes)
        let verb = transfer.direction.word + "中"
        if transfer.totalBytes > 0 {
            let done = TransferSize.text(bytes: transfer.doneBytes)
            let total = TransferSize.text(bytes: transfer.totalBytes)
            detail = "\(verb) · \(done) / \(total)"
            let rounded = Int((Double(transfer.doneBytes) * 100 / Double(transfer.totalBytes)).rounded())
            percent = "\(transfer.doneBytes < transfer.totalBytes ? min(rounded, 99) : 100)%"
        } else {
            detail = verb
            percent = nil
        }
    }
}

/// One finished transfer below 「最近完成」 (spec 2611.0007, "Menu lists recent transfers").
struct RecentTransferRow: Equatable, Identifiable {
    static let retryTitle = "重試"

    let id: String
    let sign: TransferSign
    /// User data: shown, never logged.
    let name: String
    let detail: String
    let isFailure: Bool
    /// The kind of error that 「重試」 tries again; nil = no button.
    let retry: ErrorClass?

    init(_ transfer: TransferRecord, now: Int64, timeZone: TimeZone) {
        id = transfer.id
        name = transfer.name
        isFailure = transfer.state == .failed
        let parts: [String?]
        if isFailure {
            sign = .failed
            parts = [transfer.direction.word + "失敗", transfer.errorClass?.shortReason]
            retry = transfer.errorClass == .quota ? .quota : nil
        } else {
            sign = .completed
            let size = transfer.totalBytes > 0 ? TransferSize.text(bytes: transfer.totalBytes) : nil
            let time = ClockText.text(milliseconds: transfer.finishedAt ?? transfer.startedAt, now: now, timeZone: timeZone)
            parts = ["已" + transfer.direction.word, size, time]
            retry = nil
        }
        detail = parts.compactMap { $0 }.joined(separator: " · ")
    }
}

/// What the menu shows of the transfers and the issues (spec 2611.0007, "Menu shows sync progress"
/// to "Menu shows the issue count notice").
struct SyncStatusModel: Equatable {
    static let activeCap = 3
    static let recentCap = 4
    static let recentTitle = "最近完成"
    static let issueButtonTitle = "查看"

    /// The menu's title while transfers run; nil otherwise.
    let title: String?
    let progress: SyncProgress?
    let activeRows: [ActiveTransferRow]
    /// How many running transfers have no row.
    let moreLine: String?
    /// Empty while transfers run.
    let recentRows: [RecentTransferRow]
    let issueNotice: String?

    /// `now` in Unix milliseconds. The transfers show only in `running`; the issues in each state.
    init(state: HostState, digest: ActivityDigest, trafficRate: TrafficRate?, now: Int64, timeZone: TimeZone) {
        let isRunning = if case .running = state { true } else { false }
        let active = isRunning ? digest.activeTransfers : []
        let recent = isRunning && active.isEmpty ? digest.recentTransfers : []
        title = active.isEmpty ? nil : "正在同步 \(active.count) 個項目"
        progress = active.isEmpty ? nil : Self.progress(of: active, trafficRate: trafficRate)
        activeRows = active.prefix(Self.activeCap).map(ActiveTransferRow.init)
        moreLine = active.count > Self.activeCap ? "還有 \(active.count - Self.activeCap) 個項目" : nil
        recentRows = recent.prefix(Self.recentCap).map { RecentTransferRow($0, now: now, timeZone: timeZone) }
        issueNotice = digest.issues.isEmpty ? nil : IssueListModel.countText(digest.issues.count)
    }

    var hasList: Bool {
        !activeRows.isEmpty || !recentRows.isEmpty || issueNotice != nil
    }

    private static func progress(of transfers: [TransferRecord], trafficRate: TrafficRate?) -> SyncProgress {
        let done = transfers.reduce(UInt64(0)) { $0 &+ $1.doneBytes }
        let total = transfers.reduce(UInt64(0)) { $0 &+ $1.totalBytes }
        return SyncProgress(
            fraction: TransferFraction.of(done: done, total: total),
            sizeText: TransferSize.pair(done: done, total: total),
            rateText: TrafficRateText.line(trafficRate)
        )
    }
}

enum TransferFraction {
    /// 0 without a total; at most 1.
    static func of(done: UInt64, total: UInt64) -> Double {
        guard total > 0 else { return 0 }
        return min(1, Double(done) / Double(total))
    }
}

private extension TransferDirection {
    var word: String {
        switch self {
        case .download: "下載"
        case .upload: "上傳"
        }
    }
}

private extension ErrorClass {
    /// The reason after 「上傳失敗 · 」; nil when the kind says nothing more.
    var shortReason: String? {
        switch self {
        case .quota: "NAS 空間不足"
        case .illegalName: "NAS 不接受這個檔名"
        case .permission: "沒有寫入權限"
        case .locked: "檔案被鎖定"
        case .other: nil
        }
    }
}
