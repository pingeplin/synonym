import Shared

/// What the menu shows of `activity.json` at one time (design 2611.0009, 「HostApp 讀取」).
struct ActivityDigest: Equatable {
    /// A file that is older than this many milliseconds has no writer: its active transfers
    /// are not in progress.
    static let staleAfter: Int64 = 5000

    static let empty = ActivityDigest(snapshot: nil, now: 0)

    /// In the order they started. Empty when the file is stale.
    let activeTransfers: [TransferRecord]
    /// Completed and failed transfers: the failed ones first, then the newest first.
    let recentTransfers: [TransferRecord]
    /// The issue seen last is first.
    let issues: [IssueRecord]

    /// `now` in Unix milliseconds.
    init(snapshot: ActivitySnapshot?, now: Int64) {
        let transfers = snapshot?.transfers ?? []
        let isStale = snapshot.map { now - $0.writtenAt > Self.staleAfter } ?? true
        activeTransfers = isStale ? [] : transfers.filter { $0.state == .active }.sorted { $0.startedAt < $1.startedAt }
        recentTransfers = transfers.filter { $0.state == .completed || $0.state == .failed }.sorted { first, second in
            if (first.state == .failed) != (second.state == .failed) {
                return first.state == .failed
            }
            return first.endedAt > second.endedAt
        }
        issues = (snapshot?.issues ?? []).sorted { $0.lastSeen > $1.lastSeen }
    }

    var hasLockedIssue: Bool {
        issues.contains { $0.errorClass == .locked }
    }
}

private extension TransferRecord {
    var endedAt: Int64 {
        finishedAt ?? startedAt
    }
}
