import Shared
import XCTest

/// What the menu shows of one `ActivitySnapshot` at one time (spec 2611.0007,
/// "Activity digest sorts and expires transfers").
final class ActivityDigestTests: XCTestCase {
    private func transfer(_ id: String, _ state: TransferState, startedAt: Int64, finishedAt: Int64? = nil) -> TransferRecord {
        TransferRecord(
            id: id, itemID: id, parentID: "p", name: id, direction: .download, state: state,
            startedAt: startedAt, finishedAt: finishedAt, errorClass: state == .failed ? .other : nil
        )
    }

    private func issue(_ name: String, _ errorClass: ErrorClass, lastSeen: Int64) -> IssueRecord {
        IssueRecord(itemID: nil, parentID: "p", name: name, operation: .create, errorClass: errorClass, action: .reveal, firstSeen: 1, lastSeen: lastSeen)
    }

    private var mixed: ActivitySnapshot {
        ActivitySnapshot(writer: "w", writtenAt: 100_000, transfers: [
            transfer("active-new", .active, startedAt: 90_000),
            transfer("done-old", .completed, startedAt: 10_000, finishedAt: 20_000),
            transfer("failed-old", .failed, startedAt: 5_000, finishedAt: 6_000),
            transfer("interrupted", .interrupted, startedAt: 70_000, finishedAt: 80_000),
            transfer("active-old", .active, startedAt: 50_000),
            transfer("done-new", .completed, startedAt: 30_000, finishedAt: 60_000),
            transfer("failed-new", .failed, startedAt: 40_000, finishedAt: 45_000),
            transfer("done-unfinished", .completed, startedAt: 25_000),
        ])
    }

    func testActiveTransfersInStartOrder() {
        let digest = ActivityDigest(snapshot: mixed, now: 100_000)

        XCTAssertEqual(digest.activeTransfers.map(\.id), ["active-old", "active-new"])
    }

    func testActiveTransfersAreHiddenOnlyAfterFiveSeconds() {
        let atTheLimit = ActivityDigest(snapshot: mixed, now: 105_000)
        let pastTheLimit = ActivityDigest(snapshot: mixed, now: 105_001)
        let clockBehind = ActivityDigest(snapshot: mixed, now: 99_000)

        XCTAssertEqual(ActivityDigest.staleAfter, 5000)
        XCTAssertEqual(atTheLimit.activeTransfers.map(\.id), ["active-old", "active-new"])
        XCTAssertEqual(pastTheLimit.activeTransfers, [])
        XCTAssertEqual(clockBehind.activeTransfers.map(\.id), ["active-old", "active-new"])
    }

    func testRecentTransfersFailedFirstThenNewestAndNeverStale() {
        let expected = ["failed-new", "failed-old", "done-new", "done-unfinished", "done-old"]

        XCTAssertEqual(ActivityDigest(snapshot: mixed, now: 100_000).recentTransfers.map(\.id), expected)
        XCTAssertEqual(ActivityDigest(snapshot: mixed, now: 900_000).recentTransfers.map(\.id), expected)
    }

    func testIssuesNewestFirstAndTheLockedSign() {
        let issues = [issue("a", .quota, lastSeen: 10), issue("b", .locked, lastSeen: 30), issue("c", .other, lastSeen: 20)]
        let withLocked = ActivityDigest(snapshot: ActivitySnapshot(writer: "w", writtenAt: 0, issues: issues), now: 900_000)
        let withoutLocked = ActivityDigest(
            snapshot: ActivitySnapshot(writer: "w", writtenAt: 0, issues: [issues[0], issues[2]]), now: 0
        )

        XCTAssertEqual(withLocked.issues.map(\.name), ["b", "c", "a"])
        XCTAssertTrue(withLocked.hasLockedIssue)
        XCTAssertEqual(withoutLocked.issues.map(\.name), ["c", "a"])
        XCTAssertFalse(withoutLocked.hasLockedIssue)
    }

    func testNoFileShowsNothing() {
        let digest = ActivityDigest(snapshot: nil, now: 100_000)

        XCTAssertEqual(digest.activeTransfers, [])
        XCTAssertEqual(digest.recentTransfers, [])
        XCTAssertEqual(digest.issues, [])
        XCTAssertFalse(digest.hasLockedIssue)
        XCTAssertEqual(digest, .empty)
    }
}
