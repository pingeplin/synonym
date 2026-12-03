import Shared

/// The round sign at the start of an issue row.
enum IssueSign: Equatable {
    case failed, locked

    var accessibilityLabel: String {
        switch self {
        case .failed: "無法同步"
        case .locked: "沒有權限"
        }
    }
}

/// What the button of an issue row does.
enum IssueRowAction: Equatable {
    /// Tries again every item with this kind of error.
    case retry(ErrorClass)
    case reveal
}

/// One row of the issue list (spec 2611.0007, "Issue row shows reason and action").
struct IssueRow: Equatable, Identifiable {
    let id: String
    /// User data: shown, never logged.
    let name: String
    let sign: IssueSign
    let reason: String
    let hint: String?
    let actionTitle: String
    let action: IssueRowAction
    let issue: IssueRecord

    init(_ issue: IssueRecord) {
        self.issue = issue
        id = issue.key
        name = issue.name
        sign = issue.errorClass == .permission ? .locked : .failed
        reason = Self.reason(of: issue)
        hint = issue.errorClass == .permission ? "如果你需要修改這個檔案，請向 NAS 的管理員要求寫入權限。" : nil
        switch issue.action {
        case .retry where ResolvableError(retrying: issue.errorClass) != nil:
            (actionTitle, action) = ("重試", .retry(issue.errorClass))
        case .rename:
            (actionTitle, action) = ("重新命名", .reveal)
        case .retry, .reveal:
            (actionTitle, action) = ("在 Finder 中顯示", .reveal)
        }
    }

    private static func reason(of issue: IssueRecord) -> String {
        let failure = issue.operation.word + "失敗："
        switch issue.errorClass {
        case .quota: return failure + "NAS 的空間不足。"
        case .illegalName: return "NAS 不接受這個檔名。"
        case .permission: return "你的帳號沒有寫入這個資料夾的權限。"
        case .locked: return failure + "檔案被鎖定，稍後會自動重試。"
        case .other: return failure + (issue.nasCode.map { "NAS 回傳錯誤 \($0)。" } ?? "無法同步。")
        }
    }
}

/// What the 「問題」 tab shows (spec 2611.0007, "Issue list shows title and retry all").
struct IssueListModel: Equatable {
    static let retryAllTitle = "全部重試"

    let title: String
    let rows: [IssueRow]
    /// The kinds of error that 「全部重試」 tries again; empty = no button.
    let retryClasses: [ErrorClass]
    let retryNote: String?

    init(issues: [IssueRecord]) {
        rows = issues.map(IssueRow.init)
        title = issues.isEmpty ? "沒有無法同步的項目" : Self.countText(issues.count)
        let retried = rows.compactMap { row -> ErrorClass? in
            if case .retry(let errorClass) = row.action { errorClass } else { nil }
        }
        retryClasses = ErrorClass.allCases.filter(retried.contains)
        retryNote = retryClasses.isEmpty ? nil : "重試會套用到所有同一類的項目。"
    }

    static func countText(_ count: Int) -> String {
        "\(count) 個項目無法同步"
    }
}

private extension IssueOperation {
    var word: String {
        switch self {
        case .create, .modifyContent: "上傳"
        case .rename: "重新命名"
        case .move: "移動"
        case .delete: "刪除"
        }
    }
}
