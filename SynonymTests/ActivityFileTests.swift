import Shared
import XCTest

/// The contract of `activity.json` (design 2611.0009, track T2).
final class ActivityFileTests: XCTestCase {
    private var folder: URL!
    private var file: ActivityFile!

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("activity-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        file = ActivityFile(url: Identifiers.activityURL(in: folder))
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
    }

    private func transfer(_ id: String, state: TransferState, finishedAt: Int64? = nil) -> TransferRecord {
        TransferRecord(id: id, itemID: "item-\(id)", parentID: "parent", name: "\(id).bin", direction: .upload,
                       doneBytes: 1, totalBytes: 2, state: state, startedAt: 1, finishedAt: finishedAt)
    }

    private func issue(_ name: String, lastSeen: Int64) -> IssueRecord {
        IssueRecord(itemID: nil, parentID: "parent", name: name, operation: .create, errorClass: .quota,
                    action: .retry, firstSeen: 1, lastSeen: lastSeen)
    }

    func testAWrittenSnapshotIsReadBackEqual() throws {
        let snapshot = ActivitySnapshot(
            writer: "w", writtenAt: 1_000,
            transfers: [transfer("a", state: .active), transfer("b", state: .failed, finishedAt: 9)],
            issues: [IssueRecord(itemID: "i", parentID: "p", name: "報告:1.txt", operation: .rename, errorClass: .other,
                                 nasCode: 1002, action: .reveal, firstSeen: 5, lastSeen: 6)]
        )
        try file.write(snapshot)
        XCTAssertEqual(file.read(), snapshot)
        XCTAssertEqual(file.url.lastPathComponent, "activity.json")
    }

    func testTheFileHasMode0600AndNoTemporaryFileStays() throws {
        try file.write(ActivitySnapshot(writer: "w", writtenAt: 1))
        try file.write(ActivitySnapshot(writer: "w", writtenAt: 2))
        let mode = try FileManager.default.attributesOfItem(atPath: file.url.path)[.posixPermissions] as? NSNumber
        XCTAssertEqual(mode?.intValue, 0o600)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.path), ["activity.json"])
        XCTAssertEqual(file.read()?.writtenAt, 2)
    }

    func testNoFileGarbageAndAnotherVersionReadAsNil() throws {
        XCTAssertNil(file.read())
        try Data("{".utf8).write(to: file.url)
        XCTAssertNil(file.read())
        try Data(#"{"version":2,"writer":"w","writtenAt":1,"transfers":[],"issues":[]}"#.utf8).write(to: file.url)
        XCTAssertNil(file.read())
        try Data(#"{"version":1,"writer":"w","writtenAt":1,"transfers":[],"issues":[]}"#.utf8).write(to: file.url)
        XCTAssertEqual(file.read(), ActivitySnapshot(writer: "w", writtenAt: 1))
    }

    func testWritingToAMissingFolderThrowsAndRemoveDeletesTheFile() throws {
        let missing = ActivityFile(url: folder.appendingPathComponent("none/activity.json"))
        XCTAssertThrowsError(try missing.write(ActivitySnapshot(writer: "w", writtenAt: 1)))
        try file.write(ActivitySnapshot(writer: "w", writtenAt: 1))
        file.remove()
        XCTAssertNil(file.read())
    }

    func testTrimKeepsEveryActiveTransferAndTheNewest50Finished() {
        let active = (0 ..< 3).map { transfer("active\($0)", state: .active) }
        let finished = (1 ... 60).map { transfer("done\($0)", state: .completed, finishedAt: Int64($0)) }
        let trimmed = ActivitySnapshot(writer: "w", writtenAt: 1, transfers: finished + active).trimmed()
        XCTAssertEqual(trimmed.transfers.prefix(3).map(\.id), ["active0", "active1", "active2"])
        XCTAssertEqual(trimmed.transfers.count, 53)
        XCTAssertEqual(trimmed.transfers[3].id, "done60")
        XCTAssertEqual(trimmed.transfers.last?.id, "done11")
    }

    func testTrimKeepsThe200IssuesSeenLast() {
        let issues = (1 ... 205).map { issue("f\($0)", lastSeen: Int64($0)) }
        let trimmed = ActivitySnapshot(writer: "w", writtenAt: 1, issues: issues).trimmed()
        XCTAssertEqual(trimmed.issues.count, 200)
        XCTAssertEqual(trimmed.issues.first?.name, "f205")
        XCTAssertEqual(trimmed.issues.last?.name, "f6")
    }

    func testIssueKeyIsTheItemOrItsPlaceWithTheOperation() {
        XCTAssertEqual(issue("a.txt", lastSeen: 1).key, "parent/a.txt#create")
        var known = issue("a.txt", lastSeen: 1)
        known.itemID = "42"
        known.operation = .modifyContent
        XCTAssertEqual(known.key, "42#modifyContent")
    }
}
