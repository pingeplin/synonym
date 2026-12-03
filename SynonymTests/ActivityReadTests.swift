import FileProvider
import Shared
import XCTest

/// How the HostApp reads `activity.json`, deletes it and shows the item of an issue (spec
/// 2611.0007, "Activity file is read on polls and ticks", "Sign-out deletes the activity file",
/// "Reveal issue opens the item in Finder").
@MainActor
final class ActivityReadTests: XCTestCase {
    private func transfer(_ id: String, state: TransferState, startedAt: Int64) -> TransferRecord {
        TransferRecord(id: id, itemID: id, parentID: "folder-1", name: "\(id).bin", direction: .upload, state: state, startedAt: startedAt)
    }

    private func issue(parentID: String = "folder-1", name: String = "報告.docx") -> IssueRecord {
        IssueRecord(itemID: nil, parentID: parentID, name: name, operation: .create, errorClass: .quota, action: .retry, firstSeen: 1, lastSeen: 2)
    }

    // MARK: "Activity file is read on polls and ticks"

    func testWithTheMenuClosedEachSuccessfulPollReadsOnce() async {
        let h = Harness()
        await h.signedIn()

        await h.clock.advance(to: 65)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 60])
        XCTAssertEqual(h.activity.readTimes, [0, 30, 60])
    }

    func testAFailedPollDoesNotRead() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 65)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 60])
        XCTAssertEqual(h.activity.readTimes, [0, 60])
    }

    func testTheOpenMenuReadsAtOnceThenEverySecondUntilItCloses() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 10)

        h.controller.menuOpened()
        h.controller.menuOpened()
        await h.clock.advance(to: 12.5)
        h.controller.menuClosed()
        await h.clock.advance(to: 29)

        XCTAssertEqual(h.activity.readTimes, [0, 10, 11, 12])
    }

    func testTheOpenMenuAlsoReadsAfterAPoll() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 28)

        h.controller.menuOpened()
        await h.clock.advance(to: 30.5)

        XCTAssertEqual(h.activity.readTimes.sorted(), [0, 28, 29, 30, 30])
    }

    func testTheSnapshotIsPublishedAsItWasRead() async {
        let h = Harness()
        await h.signedIn()
        let snapshot = ActivitySnapshot(
            writer: "w", writtenAt: h.milliseconds(10),
            transfers: [transfer("t1", state: .completed, startedAt: h.milliseconds(5))], issues: [issue()]
        )
        h.activity.snapshot = snapshot
        await h.clock.advance(to: 10)

        h.controller.menuOpened()
        let shown = (h.controller.activity, h.controller.activityDigest)
        h.activity.snapshot = nil
        await h.clock.advance(to: 11)

        XCTAssertEqual(shown.0, snapshot)
        XCTAssertEqual(shown.1, ActivityDigest(snapshot: snapshot, now: h.milliseconds(10)))
        XCTAssertEqual(shown.1.recentTransfers.map(\.id), ["t1"])
        XCTAssertNil(h.controller.activity)
        XCTAssertEqual(h.controller.activityDigest, .empty)
    }

    func testActiveTransfersLeaveTheDigestWhenTheFileGetsStale() async {
        let h = Harness()
        await h.signedIn()
        let snapshot = ActivitySnapshot(
            writer: "w", writtenAt: h.milliseconds(10), transfers: [transfer("t1", state: .active, startedAt: h.milliseconds(9))]
        )
        h.activity.snapshot = snapshot
        await h.clock.advance(to: 10)

        h.controller.menuOpened()
        await h.clock.advance(to: 15)
        let fresh = h.controller.activityDigest.activeTransfers.map(\.id)
        await h.clock.advance(to: 16)

        XCTAssertEqual(fresh, ["t1"])
        XCTAssertEqual(h.controller.activityDigest.activeTransfers, [])
        XCTAssertEqual(h.controller.activity, snapshot)
    }

    // MARK: "Sign-out deletes the activity file"

    func testSignOutDeletesTheActivityFileAndForgetsTheSnapshot() async {
        let h = Harness()
        await h.signedIn()
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(30), issues: [issue()])
        await h.clock.advance(to: 30)
        let before = h.controller.activity

        await h.controller.signOut()

        XCTAssertEqual(before, h.activity.snapshot)
        XCTAssertTrue(h.log.contains(inOrder: ["deleteSecrets", "deleteStoreFiles", "deleteActivityFile", "clearConfig"]))
        XCTAssertEqual(h.log.count("deleteActivityFile"), 1)
        XCTAssertNil(h.controller.activity)
        XCTAssertEqual(h.controller.activityDigest, .empty)
    }

    func testAFileThatCannotBeDeletedIsLoggedAndTheSignOutEnds() async {
        let h = Harness()
        await h.signedIn()
        h.cleaner.activityDeleteError = FakeFailure()

        await h.controller.signOut()

        XCTAssertEqual(h.hostLog.warnings, ["cannot delete the activity file: NSError1"])
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertNil(h.accounts.config)
    }

    func testLocalDataDeletesOnlyTheActivityFile() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("synonym-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = folder.appendingPathComponent("sync.sqlite")
        let activity = Identifiers.activityURL(in: folder)
        let data = LocalData(storeURL: store, activityURL: activity)
        try Data("store".utf8).write(to: store)
        try ActivityFile(url: activity).write(ActivitySnapshot(writer: "w", writtenAt: 1))

        try data.deleteStoreFiles()
        let afterStore = FileManager.default.fileExists(atPath: activity.path)
        try Data("store".utf8).write(to: store)
        try data.deleteActivityFile()
        try data.deleteActivityFile()

        XCTAssertTrue(afterStore)
        XCTAssertFalse(FileManager.default.fileExists(atPath: activity.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: store.path))
        XCTAssertEqual(activity.lastPathComponent, "activity.json")
    }

    // MARK: "Reveal issue opens the item in Finder"

    private let folder = URL(fileURLWithPath: "/Users/tester/Library/CloudStorage/Synonym-Synonym/文件")

    func testRevealShowsTheNameInsideTheParentFolder() async {
        let h = Harness()
        await h.signedIn()
        h.domains.itemURLs = ["folder-1": folder, "folder-2": URL(fileURLWithPath: "/other")]
        let state = h.controller.state

        await h.controller.revealIssue(issue())

        XCTAssertEqual(h.revealer.revealed, [folder.appendingPathComponent("報告.docx")])
        XCTAssertEqual(h.revealer.revealed.first?.path, "/Users/tester/Library/CloudStorage/Synonym-Synonym/文件/報告.docx")
        XCTAssertEqual(h.log.names.filter { $0.hasPrefix("itemURL") }, ["itemURL(synonym,folder-1)"])
        XCTAssertEqual(h.controller.state, state)
        XCTAssertEqual(h.hostLog.warnings, [])
    }

    func testTheRootIsPassedAsTheCoreID() async {
        let h = Harness()
        await h.signedIn()
        h.domains.itemURLs = [Identifiers.rootContainer: h.domains.url]

        await h.controller.revealIssue(issue(parentID: Identifiers.rootContainer, name: "a.txt"))

        XCTAssertEqual(h.revealer.revealed, [h.domains.url.appendingPathComponent("a.txt")])
        XCTAssertEqual(h.log.count("itemURL(synonym,__root__)"), 1)
    }

    func testAnUnknownFolderIsLoggedWithoutTheName() async {
        let h = Harness()
        await h.signedIn()
        let state = h.controller.state

        await h.controller.revealIssue(issue())

        XCTAssertEqual(h.revealer.revealed, [])
        XCTAssertEqual(h.hostLog.warnings, ["cannot find the item of the issue: NSError-1005"])
        XCTAssertEqual(h.controller.state, state)
    }

    func testNothingIsLookedUpWithoutADomainFolder() async {
        let h = Harness()
        h.domains.itemURLs = ["folder-1": folder]

        await h.controller.revealIssue(issue())

        XCTAssertEqual(h.revealer.revealed, [])
        XCTAssertEqual(h.log.names, [])
    }

    func testThePausedStateCanReveal() async {
        let h = Harness()
        await ScreenState.paused.arrange(h)
        h.domains.itemURLs = ["folder-1": folder]

        await h.controller.revealIssue(issue())

        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertEqual(h.revealer.revealed, [folder.appendingPathComponent("報告.docx")])
    }
}
