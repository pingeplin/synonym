import Shared
import XCTest

/// The issue list: its rows, its header, its actions and when its tab shows
/// (spec 2611.0007, "Issue row shows reason and action" to "Issues tab appears only when needed").
@MainActor
final class IssueListTests: XCTestCase {
    private let quotaSignal = "signalErrorResolved(synonym,insufficientQuota)"
    private let unreachableSignal = "signalErrorResolved(synonym,serverUnreachable)"

    private func issue(
        _ errorClass: ErrorClass, _ action: IssueAction, name: String = "報告.docx",
        operation: IssueOperation = .create, nasCode: Int64? = nil, itemID: String? = nil, lastSeen: Int64 = 2
    ) -> IssueRecord {
        IssueRecord(
            itemID: itemID, parentID: "folder-1", name: name, operation: operation, errorClass: errorClass,
            nasCode: nasCode, action: action, firstSeen: 1, lastSeen: lastSeen
        )
    }

    private func signals(_ h: Harness) -> [String] {
        h.log.names.filter { $0.hasPrefix("signalErrorResolved") }
    }

    // MARK: "Issue row shows reason and action"

    func testReasonOfEachErrorClass() {
        let rows = [
            IssueRow(issue(.quota, .retry)),
            IssueRow(issue(.illegalName, .rename)),
            IssueRow(issue(.permission, .reveal)),
            IssueRow(issue(.locked, .reveal)),
            IssueRow(issue(.other, .reveal, nasCode: 1002)),
            IssueRow(issue(.other, .reveal)),
        ]

        XCTAssertEqual(rows.map(\.reason), [
            "上傳失敗：NAS 的空間不足。",
            "NAS 不接受這個檔名。",
            "你的帳號沒有寫入這個資料夾的權限。",
            "上傳失敗：檔案被鎖定，稍後會自動重試。",
            "上傳失敗：NAS 回傳錯誤 1002。",
            "上傳失敗：無法同步。",
        ])
        XCTAssertEqual(rows.map(\.hint), [
            nil, nil, "如果你需要修改這個檔案，請向 NAS 的管理員要求寫入權限。", nil, nil, nil,
        ])
        XCTAssertEqual(rows.map(\.sign), [.failed, .failed, .locked, .failed, .failed, .failed])
        XCTAssertEqual(IssueSign.failed.accessibilityLabel, "無法同步")
        XCTAssertEqual(IssueSign.locked.accessibilityLabel, "沒有權限")
    }

    func testTheReasonNamesTheOperation() {
        let operations: [IssueOperation] = [.create, .modifyContent, .rename, .move, .delete]

        XCTAssertEqual(operations.map { IssueRow(issue(.other, .reveal, operation: $0, nasCode: 1002)).reason }, [
            "上傳失敗：NAS 回傳錯誤 1002。", "上傳失敗：NAS 回傳錯誤 1002。", "重新命名失敗：NAS 回傳錯誤 1002。",
            "移動失敗：NAS 回傳錯誤 1002。", "刪除失敗：NAS 回傳錯誤 1002。",
        ])
        XCTAssertEqual(IssueRow(issue(.quota, .retry, operation: .move)).reason, "移動失敗：NAS 的空間不足。")
        XCTAssertEqual(IssueRow(issue(.locked, .reveal, operation: .delete)).reason, "刪除失敗：檔案被鎖定，稍後會自動重試。")
    }

    func testTheRowKeepsTheNameTheKeyAndTheRecord() {
        let record = issue(.illegalName, .rename, name: "報告:最終版.docx", itemID: "file-9")

        let row = IssueRow(record)

        XCTAssertEqual(row.name, "報告:最終版.docx")
        XCTAssertEqual(row.id, "file-9#create")
        XCTAssertEqual(row.id, record.key)
        XCTAssertEqual(row.issue, record)
    }

    func testButtonOfEachAction() {
        let rows = [
            IssueRow(issue(.quota, .retry)),
            IssueRow(issue(.locked, .retry)),
            IssueRow(issue(.illegalName, .rename)),
            IssueRow(issue(.permission, .reveal)),
            IssueRow(issue(.other, .retry, nasCode: 1002)),
        ]

        XCTAssertEqual(rows.map(\.actionTitle), ["重試", "重試", "重新命名", "在 Finder 中顯示", "在 Finder 中顯示"])
        XCTAssertEqual(rows.map(\.action), [.retry(.quota), .retry(.locked), .reveal, .reveal, .reveal])
    }

    // MARK: "Issue list shows title and retry all"

    func testTitleCountsTheRowsInTheOrderOfTheIssues() {
        let issues = [issue(.permission, .reveal, name: "c"), issue(.quota, .retry, name: "a"), issue(.illegalName, .rename, name: "b")]

        let list = IssueListModel(issues: issues)

        XCTAssertEqual(list.title, "3 個項目無法同步")
        XCTAssertEqual(list.rows.map(\.name), ["c", "a", "b"])
        XCTAssertEqual(list.rows, issues.map(IssueRow.init))
    }

    func testWithoutIssues() {
        let list = IssueListModel(issues: [])

        XCTAssertEqual(list.title, "沒有無法同步的項目")
        XCTAssertEqual(list.rows, [])
        XCTAssertEqual(list.retryClasses, [])
        XCTAssertNil(list.retryNote)
    }

    func testRetryAllCoversEachRetriedClassOnce() {
        let list = IssueListModel(issues: [
            issue(.locked, .retry, name: "a"), issue(.quota, .retry, name: "b"), issue(.quota, .retry, name: "c"),
            issue(.permission, .reveal, name: "d"), issue(.other, .retry, name: "e"),
        ])

        XCTAssertEqual(list.retryClasses, [.quota, .locked])
        XCTAssertEqual(list.retryNote, "重試會套用到所有同一類的項目。")
        XCTAssertEqual(IssueListModel.retryAllTitle, "全部重試")
    }

    func testWithoutARetryRowThereIsNoRetryAllAndNoNote() {
        let list = IssueListModel(issues: [issue(.permission, .reveal, name: "a"), issue(.illegalName, .rename, name: "b")])

        XCTAssertEqual(list.title, "2 個項目無法同步")
        XCTAssertEqual(list.retryClasses, [])
        XCTAssertNil(list.retryNote)
    }

    // MARK: "Issue list actions signal or reveal"

    func testRetryRowSignalsItsClassAndRevealsNothing() async {
        let h = Harness()
        await h.signedIn()
        h.domains.itemURLs = ["folder-1": URL(fileURLWithPath: "/sync/文件")]

        await h.controller.perform(IssueRow(issue(.quota, .retry)))

        XCTAssertEqual(signals(h), [quotaSignal])
        XCTAssertEqual(h.revealer.revealed, [])
    }

    func testRevealRowShowsTheItemAndSignalsNothing() async {
        let h = Harness()
        await h.signedIn()
        h.domains.itemURLs = ["folder-1": URL(fileURLWithPath: "/sync/文件")]

        await h.controller.perform(IssueRow(issue(.illegalName, .rename)))

        XCTAssertEqual(h.revealer.revealed.map(\.path), ["/sync/文件/報告.docx"])
        XCTAssertEqual(signals(h), [])
    }

    func testRetryAllSignalsEachClassOnce() async {
        let h = Harness()
        await h.signedIn()
        let list = IssueListModel(issues: [
            issue(.locked, .retry, name: "a"), issue(.quota, .retry, name: "b"), issue(.quota, .retry, name: "c"), issue(.permission, .reveal, name: "d"),
        ])

        await h.controller.retryAll(list)

        XCTAssertEqual(signals(h).sorted(), [quotaSignal, unreachableSignal])
        XCTAssertEqual(h.revealer.revealed, [])
    }

    func testTheControllerListIsTheListOfTheDigest() async {
        let h = Harness()
        await h.signedIn()
        let empty = h.controller.issueList
        let issues = [issue(.quota, .retry, name: "old", lastSeen: 1), issue(.permission, .reveal, name: "new", lastSeen: 5)]
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(1), issues: issues)

        await h.clock.advance(to: 31)

        XCTAssertEqual(empty, IssueListModel(issues: []))
        XCTAssertEqual(h.controller.issueList.rows.map(\.name), ["new", "old"])
        XCTAssertEqual(h.controller.issueList, IssueListModel(issues: h.controller.activityDigest.issues))
    }

    // MARK: "Issues tab appears only when needed"

    func testTabsAndTheTitleOfTheIssueTab() {
        XCTAssertEqual(SettingsTab.allCases, [.account, .general, .connection, .advanced, .issues, .about])
        XCTAssertEqual(SettingsTab.allCases.map(\.title), ["帳號", "一般", "連線", "進階", "問題", "關於"])
    }

    func testTheIssueTabShowsWithIssuesOrWhileItIsSelected() {
        let withoutIssueTab: [SettingsTab] = [.account, .general, .connection, .advanced, .about]

        XCTAssertEqual(SettingsTab.shown(hasIssues: true, selected: .account), SettingsTab.allCases)
        XCTAssertEqual(SettingsTab.shown(hasIssues: false, selected: .account), withoutIssueTab)
        XCTAssertEqual(SettingsTab.shown(hasIssues: false, selected: .about), withoutIssueTab)
        XCTAssertEqual(SettingsTab.shown(hasIssues: false, selected: .issues), SettingsTab.allCases)
        XCTAssertEqual(SettingsTab.shown(hasIssues: true, selected: .issues), SettingsTab.allCases)
    }
}
