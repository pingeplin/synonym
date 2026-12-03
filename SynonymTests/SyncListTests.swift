import Shared
import XCTest

/// The transfers and the issue notice in the menu, and the menu-bar mark with issues
/// (spec 2611.0007, "Menu bar icon shows issues while running" to "Menu shows the issue count notice").
@MainActor
final class SyncListTests: XCTestCase {
    private static let taipei = TimeZone(secondsFromGMT: 8 * 3600)!
    /// 2026-11-13 14:41 in UTC+8.
    private nonisolated static let afternoon: Int64 = 1_794_552_060_000
    /// 2026-11-13 23:00 in UTC+8.
    private static let now: Int64 = 1_794_582_000_000

    private static let states: [HostState] = [
        .signedOut, .registering, .needsEnable, .running(lastSync: nil), .offline, .needsSignIn,
        .needsRelayConsent, .needsCertificateTrust(expected: "E", actual: "A"), .signingOut,
        .error(.unreachable), .error(.registerFailed(retries: 1, waited: 2)), .error(.removeFailed(recoveries: 1, waited: 2)),
        .paused,
    ]

    private func active(
        _ id: String, _ direction: TransferDirection = .download, done: UInt64 = 0, total: UInt64 = 0, startedAt: Int64 = 0
    ) -> TransferRecord {
        TransferRecord(
            id: id, itemID: id, parentID: "p", name: "\(id).bin", direction: direction,
            doneBytes: done, totalBytes: total, startedAt: startedAt
        )
    }

    private func finished(
        _ id: String, _ direction: TransferDirection, total: UInt64 = 0, at finishedAt: Int64? = afternoon,
        startedAt: Int64 = 0, failed errorClass: ErrorClass?? = nil
    ) -> TransferRecord {
        TransferRecord(
            id: id, itemID: id, parentID: "p", name: "\(id).bin", direction: direction, doneBytes: total, totalBytes: total,
            state: errorClass == nil ? .completed : .failed, startedAt: startedAt, finishedAt: finishedAt,
            errorClass: errorClass ?? nil
        )
    }

    private func issue(_ name: String) -> IssueRecord {
        IssueRecord(itemID: nil, parentID: "p", name: name, operation: .create, errorClass: .quota, action: .retry, firstSeen: 1, lastSeen: 1)
    }

    private func digest(_ transfers: [TransferRecord] = [], issues: [IssueRecord] = []) -> ActivityDigest {
        ActivityDigest(snapshot: ActivitySnapshot(writer: "w", writtenAt: Self.now, transfers: transfers, issues: issues), now: Self.now)
    }

    private func model(
        _ digest: ActivityDigest, state: HostState = .running(lastSync: nil), rate: TrafficRate? = nil
    ) -> MenuModel {
        MenuModel(
            state: state, route: .lanIp, menuIsOpen: true, trafficRate: rate,
            activity: digest, now: Self.now, timeZone: Self.taipei
        )
    }

    private func plain(_ state: HostState, rate: TrafficRate? = nil) -> MenuModel {
        MenuModel(state: state, route: .lanIp, menuIsOpen: true, trafficRate: rate)
    }

    private func recentRow(_ transfer: TransferRecord) -> RecentTransferRow {
        RecentTransferRow(transfer, now: Self.now, timeZone: Self.taipei)
    }

    // MARK: "Menu bar icon shows issues while running"

    func testIssuesTurnOnlyTheRunningMarkIntoAttention() {
        XCTAssertEqual(Self.states.map { MarkVariant(state: $0, hasIssues: true) }, [
            .notReady, .notReady, .attention, .attention, .offline, .attention,
            .attention, .attention, .notReady,
            .offline, .attention, .attention,
            .paused,
        ])
    }

    func testWithoutIssuesTheMarkIsTheMarkOfTheState() {
        XCTAssertEqual(Self.states.map { MarkVariant(state: $0, hasIssues: false) }, Self.states.map(MarkVariant.init))
        XCTAssertEqual(MarkVariant(state: .running(lastSync: nil), hasIssues: false), .connected)
    }

    func testTheControllerMarkFollowsTheIssuesOfTheFile() async {
        let h = Harness()
        await h.signedIn()
        let before = h.controller.markVariant
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(1), issues: [issue("a.txt")])

        await h.clock.advance(to: 31)
        let withIssue = h.controller.markVariant
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(40))
        await h.clock.advance(to: 61)

        XCTAssertEqual(before, .connected)
        XCTAssertEqual(withIssue, .attention)
        XCTAssertEqual(h.controller.markVariant, .connected)
    }

    // MARK: "Transfer size text uses decimal units"

    func testSizeText() {
        let sizes: [UInt64] = [
            0, 999, 1000, 1499, 1500, 999_499, 999_500, 84_000_000, 52_149_999, 999_949_999, 999_950_000, 2_560_000_000,
        ]
        XCTAssertEqual(sizes.map(TransferSize.text(bytes:)), [
            "0 B", "999 B", "1 KB", "1 KB", "2 KB", "999 KB", "1.0 MB", "84.0 MB", "52.1 MB", "999.9 MB", "1.0 GB", "2.6 GB",
        ])
    }

    func testPairUsesTheUnitOfTheTotalOnce() {
        XCTAssertEqual(TransferSize.pair(done: 61_300_000, total: 161_600_000), "61.3 / 161.6 MB")
        XCTAssertEqual(TransferSize.pair(done: 500, total: 2_000_000), "0.0 / 2.0 MB")
        XCTAssertEqual(TransferSize.pair(done: 1500, total: 900_000), "2 / 900 KB")
        XCTAssertEqual(TransferSize.pair(done: 5, total: 0), "—")
    }

    // MARK: "Clock text uses 12-hour time"

    func testClockTextOfToday() {
        let times: [Int64] = [Self.afternoon, 1_794_499_500_000, 1_794_542_400_000, 1_794_532_020_000]
        XCTAssertEqual(times.map { ClockText.text(milliseconds: $0, now: Self.now, timeZone: Self.taipei) }, [
            "下午 2:41", "上午 12:05", "下午 12:00", "上午 9:07",
        ])
    }

    func testAnotherDayAddsTheMonthAndTheDay() {
        let yesterday: Int64 = 1_794_465_660_000
        XCTAssertEqual(ClockText.text(milliseconds: yesterday, now: Self.now, timeZone: Self.taipei), "11/12 下午 2:41")
    }

    func testTheTimeZoneDecidesTheHourAndTheDay() {
        let utc = TimeZone(secondsFromGMT: 0)!
        XCTAssertEqual(ClockText.text(milliseconds: Self.afternoon, now: Self.afternoon, timeZone: utc), "上午 6:41")
        // 00:05 on the 13th in UTC+8 is 16:05 on the 12th in UTC; `now` is 15:00 on the 13th there.
        XCTAssertEqual(ClockText.text(milliseconds: 1_794_499_500_000, now: Self.now, timeZone: utc), "11/12 下午 4:05")
    }

    // MARK: "Menu shows sync progress"

    func testRunningTransfersReplaceTheTitleTheDetailsAndTheAction() {
        let transfers = [
            active("a", done: 52_100_000, total: 84_000_000, startedAt: 1),
            active("b", .upload, done: 1_900_000, total: 4_200_000, startedAt: 2),
            active("c", done: 7_300_000, total: 40_600_000, startedAt: 3),
            active("d", total: 20_000_000, startedAt: 4),
            active("e", total: 12_800_000, startedAt: 5),
        ]

        let shown = model(digest(transfers), rate: TrafficRate(up: 340_000, down: 1_200_000))

        XCTAssertEqual(shown.title, "正在同步 5 個項目")
        XCTAssertEqual(shown.tone, .busy)
        XCTAssertEqual(shown.details, [])
        XCTAssertEqual(shown.body, .none)
        XCTAssertEqual(shown.reason, nil)
        XCTAssertEqual(shown.sync.progress, SyncProgress(
            fraction: 61_300_000.0 / 161_600_000.0, sizeText: "61.3 / 161.6 MB", rateText: "下載：1.2 MB/s　上傳：340 KB/s"
        ))
        XCTAssertEqual(shown.sync.activeRows.map(\.id), ["a", "b", "c"])
        XCTAssertEqual(shown.sync.moreLine, "還有 2 個項目")
        XCTAssertEqual(shown.sync.recentRows, [])
        XCTAssertTrue(shown.sync.hasList)
    }

    func testRowsFollowTheStartOrderOfTheDigest() {
        let transfers = [active("late", startedAt: 9), active("early", startedAt: 1), active("middle", startedAt: 5), active("last", startedAt: 10)]

        XCTAssertEqual(model(digest(transfers)).sync.activeRows.map(\.id), ["early", "middle", "late"])
    }

    func testExactlyTheCapHasNoMoreLine() {
        let three = model(digest([active("a"), active("b"), active("c")]))
        let four = model(digest([active("a"), active("b"), active("c"), active("d")]))

        XCTAssertEqual(SyncStatusModel.activeCap, 3)
        XCTAssertEqual(three.title, "正在同步 3 個項目")
        XCTAssertEqual(three.sync.activeRows.count, 3)
        XCTAssertNil(three.sync.moreLine)
        XCTAssertEqual(four.sync.activeRows.count, 3)
        XCTAssertEqual(four.sync.moreLine, "還有 1 個項目")
    }

    func testOneTransferWithoutASize() {
        let shown = model(digest([active("a")]))

        XCTAssertEqual(shown.title, "正在同步 1 個項目")
        XCTAssertEqual(shown.sync.progress, SyncProgress(fraction: 0, sizeText: "—", rateText: "下載：—　上傳：—"))
    }

    func testRunningTransfersHideTheRecentOnes() {
        let shown = model(digest([active("a"), finished("done", .download)]))

        XCTAssertEqual(shown.sync.activeRows.map(\.id), ["a"])
        XCTAssertEqual(shown.sync.recentRows, [])
    }

    func testWithoutActivityTheModelIsTheOneOfH45() {
        let rate = TrafficRate(up: 1, down: 2)
        for state in Self.states {
            let shown = model(.empty, state: state, rate: rate)
            XCTAssertEqual(shown, plain(state, rate: rate), "\(state)")
            XCTAssertFalse(shown.sync.hasList, "\(state)")
        }
    }

    // MARK: "Active transfer row shows progress"

    func testDownloadRow() {
        var transfer = active("t1", .download, done: 52_100_000, total: 84_000_000)
        transfer.name = "專案簡報.key"

        let row = ActiveTransferRow(transfer)

        XCTAssertEqual(row.id, "t1")
        XCTAssertEqual(row.sign, .download)
        XCTAssertEqual(row.sign.accessibilityLabel, "下載")
        XCTAssertEqual(row.name, "專案簡報.key")
        XCTAssertEqual(row.fraction, 52_100_000.0 / 84_000_000.0)
        XCTAssertEqual(row.detail, "下載中 · 52.1 MB / 84.0 MB")
        XCTAssertEqual(row.percent, "62%")
    }

    func testUploadRow() {
        let row = ActiveTransferRow(active("t2", .upload, done: 1_900_000, total: 4_200_000))

        XCTAssertEqual(row.sign, .upload)
        XCTAssertEqual(row.sign.accessibilityLabel, "上傳")
        XCTAssertEqual(row.detail, "上傳中 · 1.9 MB / 4.2 MB")
        XCTAssertEqual(row.percent, "45%")
    }

    func testPercentIsRoundedAndFullOnlyWhenDone() {
        let pairs: [(UInt64, UInt64)] = [(7_300_000, 40_600_000), (174, 1000), (175, 1000), (1, 1000), (995, 1000), (999, 1000), (1000, 1000)]
        let percents = pairs.map { ActiveTransferRow(active("t", done: $0.0, total: $0.1)).percent }

        XCTAssertEqual(percents, ["18%", "17%", "18%", "0%", "99%", "99%", "100%"])
    }

    func testWithoutATotalThereIsNoSizeAndNoPercent() {
        let row = ActiveTransferRow(active("t", .upload, done: 500, total: 0))

        XCTAssertEqual(row.fraction, 0)
        XCTAssertEqual(row.detail, "上傳中")
        XCTAssertNil(row.percent)
    }

    func testMoreDoneThanTheTotalIsFull() {
        let row = ActiveTransferRow(active("t", done: 2000, total: 1000))

        XCTAssertEqual(row.fraction, 1)
        XCTAssertEqual(row.percent, "100%")
    }

    // MARK: "Menu lists recent transfers"

    func testRecentRowsAreTheFirstFourOfTheDigest() {
        let transfers = [
            finished("done-1", .download, at: 1000),
            finished("failed-old", .upload, at: 500, failed: .quota),
            finished("done-5", .download, at: 5000),
            finished("done-3", .upload, at: 3000),
            finished("failed-new", .upload, at: 900, failed: .other),
            finished("done-4", .download, at: 4000),
        ]
        let rate = TrafficRate(up: 1, down: 2)

        let shown = model(digest(transfers), rate: rate)

        XCTAssertEqual(SyncStatusModel.recentCap, 4)
        XCTAssertEqual(SyncStatusModel.recentTitle, "最近完成")
        XCTAssertEqual(shown.sync.recentRows.map(\.id), ["failed-new", "failed-old", "done-5", "done-4"])
        XCTAssertEqual(shown.sync.recentRows.map(\.isFailure), [true, true, false, false])
        XCTAssertEqual(shown.sync.activeRows, [])
        XCTAssertNil(shown.sync.progress)
        XCTAssertNil(shown.sync.moreLine)
        XCTAssertTrue(shown.sync.hasList)
        let withoutActivity = plain(.running(lastSync: nil), rate: rate)
        XCTAssertEqual(shown.title, "已連線")
        XCTAssertEqual([shown.title] + shown.details, [withoutActivity.title] + withoutActivity.details)
        XCTAssertEqual(shown.tone, .ok)
        XCTAssertEqual(shown.body, .sync)
    }

    func testCompletedRow() {
        var transfer = finished("t1", .download, total: 84_000_000)
        transfer.name = "專案簡報.key"

        let row = recentRow(transfer)

        XCTAssertEqual(row.id, "t1")
        XCTAssertEqual(row.sign, .completed)
        XCTAssertEqual(row.sign.accessibilityLabel, "已完成")
        XCTAssertEqual(row.name, "專案簡報.key")
        XCTAssertEqual(row.detail, "已下載 · 84.0 MB · 下午 2:41")
        XCTAssertFalse(row.isFailure)
        XCTAssertNil(row.retry)
    }

    func testCompletedUploadWithoutASizeOrAFinishTime() {
        XCTAssertEqual(recentRow(finished("t", .upload, total: 4_200_000, at: 1_794_552_000_000)).detail, "已上傳 · 4.2 MB · 下午 2:40")
        XCTAssertEqual(recentRow(finished("t", .upload, at: Self.afternoon)).detail, "已上傳 · 下午 2:41")
        XCTAssertEqual(recentRow(finished("t", .upload, at: nil, startedAt: 1_794_532_020_000)).detail, "已上傳 · 上午 9:07")
    }

    func testFailedRowOfEachErrorClass() {
        let classes: [ErrorClass?] = [.quota, .illegalName, .permission, .locked, .other, nil]

        let rows = classes.map { recentRow(finished("t", .upload, total: 1000, failed: .some($0))) }

        XCTAssertEqual(rows.map(\.detail), [
            "上傳失敗 · NAS 空間不足", "上傳失敗 · NAS 不接受這個檔名", "上傳失敗 · 沒有寫入權限", "上傳失敗 · 檔案被鎖定",
            "上傳失敗", "上傳失敗",
        ])
        XCTAssertEqual(rows.map(\.retry), [.quota, nil, nil, nil, nil, nil])
        XCTAssertEqual(rows.map(\.sign), Array(repeating: .failed, count: 6))
        XCTAssertEqual(rows.map(\.isFailure), Array(repeating: true, count: 6))
        XCTAssertEqual(TransferSign.failed.accessibilityLabel, "失敗")
        XCTAssertEqual(RecentTransferRow.retryTitle, "重試")
    }

    func testFailedDownload() {
        XCTAssertEqual(recentRow(finished("t", .download, failed: .some(.other))).detail, "下載失敗")
        XCTAssertEqual(recentRow(finished("t", .download, failed: .some(.locked))).detail, "下載失敗 · 檔案被鎖定")
    }

    // MARK: "Sync list shows only while running"

    func testOnlyRunningShowsTheTransfers() {
        let both = digest([active("a", done: 1, total: 2), finished("done", .download)])
        let rate = TrafficRate(up: 1, down: 2)

        for state in Self.states where state != .running(lastSync: nil) {
            let shown = model(both, state: state, rate: rate)
            let expected = plain(state, rate: rate)
            XCTAssertEqual(shown.title, expected.title, "\(state)")
            XCTAssertEqual(shown.tone, expected.tone, "\(state)")
            XCTAssertEqual(shown.details, expected.details, "\(state)")
            XCTAssertEqual(shown.body, expected.body, "\(state)")
            XCTAssertNil(shown.sync.progress, "\(state)")
            XCTAssertEqual(shown.sync.activeRows, [], "\(state)")
            XCTAssertEqual(shown.sync.recentRows, [], "\(state)")
            XCTAssertFalse(shown.sync.hasList, "\(state)")
        }
    }

    func testTheControllerMenuModelCarriesTheDigest() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 10)
        let transfer = TransferRecord(
            id: "t1", itemID: "t1", parentID: "p", name: "a.bin", direction: .upload,
            doneBytes: 1_000_000, totalBytes: 4_000_000, startedAt: h.milliseconds(9)
        )
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(10), transfers: [transfer])

        h.controller.menuOpened()

        XCTAssertEqual(h.controller.menuModel.title, "正在同步 1 個項目")
        XCTAssertEqual(h.controller.menuModel.sync.activeRows.map(\.detail), ["上傳中 · 1.0 MB / 4.0 MB"])
    }

    func testTheControllerGivesItsTimeToTheRecentRows() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 10)
        let transfer = TransferRecord(
            id: "t1", itemID: "t1", parentID: "p", name: "a.bin", direction: .upload, totalBytes: 1000,
            state: .completed, startedAt: h.milliseconds(1), finishedAt: h.milliseconds(2)
        )
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(10), transfers: [transfer])

        h.controller.menuOpened()

        let time = ClockText.text(milliseconds: h.milliseconds(2), now: h.milliseconds(10), timeZone: .current)
        XCTAssertEqual(h.controller.menuModel.sync.recentRows.map(\.detail), ["已上傳 · 1 KB · \(time)"])
        XCTAssertFalse(time.contains("/"))
    }

    // MARK: "Menu shows the issue count notice"

    func testIssueNoticeCountsTheIssuesInEachState() {
        let three = digest(issues: [issue("a"), issue("b"), issue("c")])

        for state in Self.states {
            let shown = model(three, state: state)
            XCTAssertEqual(shown.sync.issueNotice, "3 個項目無法同步", "\(state)")
            XCTAssertTrue(shown.sync.hasList, "\(state)")
        }
        XCTAssertEqual(SyncStatusModel.issueButtonTitle, "查看")
    }

    func testTheNoticeStaysWhileTransfersRun() {
        let shown = model(digest([active("a")], issues: [issue("a")]))

        XCTAssertEqual(shown.title, "正在同步 1 個項目")
        XCTAssertEqual(shown.sync.issueNotice, "1 個項目無法同步")
    }

    func testNoIssuesNoNotice() {
        XCTAssertNil(model(digest([finished("done", .download)])).sync.issueNotice)
    }
}
