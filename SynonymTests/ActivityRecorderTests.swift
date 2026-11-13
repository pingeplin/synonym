import FileProvider
import Shared
import XCTest

private let t0: Int64 = 1_800_000_000_000

private final class RecordingStore: ActivityReading, ActivityWriting, @unchecked Sendable {
    private let lock = NSLock()
    private var existing: ActivitySnapshot?
    private var accepted: [ActivitySnapshot] = []
    private var failuresLeft = 0

    init(existing: ActivitySnapshot? = nil) {
        self.existing = existing
    }

    var writes: [ActivitySnapshot] {
        lock.withLock { accepted }
    }

    func failWrites(_ count: Int) {
        lock.withLock { failuresLeft = count }
    }

    func read() -> ActivitySnapshot? {
        lock.withLock { existing }
    }

    func write(_ snapshot: ActivitySnapshot) throws {
        try lock.withLock {
            if failuresLeft > 0 {
                failuresLeft -= 1
                throw POSIXError(.EIO)
            }
            accepted.append(snapshot)
        }
    }
}

private final class ManualTiming: ActivityTiming, @unchecked Sendable {
    private let lock = NSLock()
    private var milliseconds = t0
    private var waiting: [(due: Int64, action: @Sendable () -> Void)] = []

    var now: Date {
        Date(timeIntervalSince1970: Double(lock.withLock { milliseconds }) / 1000)
    }

    var waitingCount: Int {
        lock.withLock { waiting.count }
    }

    func schedule(after seconds: Double, _ action: @escaping @Sendable () -> Void) {
        lock.withLock { waiting.append((milliseconds + Int64(seconds * 1000), action)) }
    }

    /// Moves to the earliest action due by `limit` and calls it; false when there is none.
    func fireNext(upTo limit: Int64) -> Bool {
        let next: (@Sendable () -> Void)? = lock.withLock {
            guard let index = waiting.indices.filter({ waiting[$0].due <= limit }).min(by: { waiting[$0].due < waiting[$1].due }) else {
                return nil
            }
            milliseconds = waiting[index].due
            return waiting.remove(at: index).action
        }
        next?()
        return next != nil
    }

    func move(to target: Int64) {
        lock.withLock { milliseconds = target }
    }
}

private final class SinkSpy: ProgressSink, @unchecked Sendable {
    private let lock = NSLock()
    private var received: [[UInt64]] = []

    var updates: [[UInt64]] {
        lock.withLock { received }
    }

    func update(done: UInt64, total: UInt64) {
        lock.withLock { received.append([done, total]) }
    }
}

private final class LogSpy: @unchecked Sendable {
    private let lock = NSLock()
    private var written: [String] = []

    var lines: [String] {
        lock.withLock { written }
    }

    func add(_ line: String) {
        lock.withLock { written.append(line) }
    }
}

private struct QuotaError: Error {}

private struct RecorderBench {
    let store: RecordingStore
    let timing = ManualTiming()
    let log = LogSpy()
    let recorder: ActivityRecorder

    /// `QuotaError` is a quota issue that carries a code; every other error is classified as in production.
    init(existing: ActivitySnapshot? = nil, writer: String = "w1") async {
        store = RecordingStore(existing: existing)
        recorder = ActivityRecorder(
            writer: writer, store: store, timing: timing,
            classify: { $0 is QuotaError ? IssueVerdict(errorClass: .quota, nasCode: 77, action: .retry) : IssueVerdict.classify($0) },
            log: { [log] in log.add($0) }
        )
        await recorder.flush()
    }

    var last: ActivitySnapshot? {
        store.writes.last
    }

    func begin(_ operation: ActivityOperation) async -> ActivityTicket {
        let ticket = recorder.begin(operation)
        await recorder.flush()
        return ticket
    }

    func succeed(_ ticket: ActivityTicket, itemID: String? = nil) async {
        recorder.succeed(ticket, itemID: itemID)
        await recorder.flush()
    }

    func fail(_ ticket: ActivityTicket, _ error: Error) async {
        recorder.fail(ticket, error)
        await recorder.flush()
    }

    func advance(_ milliseconds: Int64) async {
        let target = Int64((timing.now.timeIntervalSince1970 * 1000).rounded()) + milliseconds
        while timing.fireNext(upTo: target) {
            await recorder.flush()
        }
        timing.move(to: target)
    }
}

private let uploadA = ActivityOperation.create(parentID: "p", name: "a.txt", hasContent: true)
private let api1002 = CoreError.Api(code: 1002, api: "SYNO.SynologyDrive.Files")

private func issue(
    _ itemID: String?, _ name: String, _ operation: IssueOperation, errorClass: ErrorClass = .other, nasCode: Int64? = 1002,
    action: IssueAction = .reveal, firstSeen: Int64 = 5, lastSeen: Int64 = 5
) -> IssueRecord {
    IssueRecord(itemID: itemID, parentID: "p", name: name, operation: operation, errorClass: errorClass, nasCode: nasCode,
                action: action, firstSeen: firstSeen, lastSeen: lastSeen)
}

private let notIssues: [Error] = [
    CoreError.Cancelled, CoreError.NotAuthenticated, CoreError.ServerUnreachable(detail: "d"), CoreError.RelayConsentRequired,
    CoreError.CertificateUntrusted(sha256: "s"), CoreError.CertificateChanged(expected: "e", actual: "a"),
    CoreError.OtpRequired, CoreError.OtpInvalid, NSFileProviderError(.notAuthenticated), NSFileProviderError(.serverUnreachable),
    CancellationError(), NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError),
]

/// Spec 2611.0010: the extension's recorder of `activity.json`.
final class ActivityRecorderTests: XCTestCase {
    // MARK: Happy path

    func testA1StartWithoutAFileWritesAnEmptySnapshot() async {
        let h = await RecorderBench()

        XCTAssertEqual(h.store.writes, [ActivitySnapshot(writer: "w1", writtenAt: t0)])
    }

    func testA2AnUploadIsActiveThenShowsProgressThenCompletes() async {
        let h = await RecorderBench()
        let inner = SinkSpy()

        let ticket = await h.begin(uploadA)
        let started = h.last
        let sink = ticket.sink(over: inner)
        sink.update(done: 40, total: 100)
        await h.advance(500)
        let moving = h.last
        sink.update(done: 100, total: 100)
        await h.advance(200)
        await h.succeed(ticket, itemID: "f1")

        XCTAssertEqual(started, ActivitySnapshot(writer: "w1", writtenAt: t0, transfers: [
            TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload,
                           doneBytes: 0, totalBytes: 0, state: .active, startedAt: t0),
        ]))
        XCTAssertEqual(moving, ActivitySnapshot(writer: "w1", writtenAt: t0 + 500, transfers: [
            TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload,
                           doneBytes: 40, totalBytes: 100, state: .active, startedAt: t0),
        ]))
        XCTAssertEqual(h.last, ActivitySnapshot(writer: "w1", writtenAt: t0 + 700, transfers: [
            TransferRecord(id: ticket.id, itemID: "f1", parentID: "p", name: "a.txt", direction: .upload,
                           doneBytes: 100, totalBytes: 100, state: .completed, startedAt: t0, finishedAt: t0 + 700),
        ]))
        XCTAssertEqual(h.store.writes.count, 4)
    }

    func testA3ADownloadIsNamedByTheLookupAndCompletes() async {
        let h = await RecorderBench()

        let operation = await ActivityOperation.download(id: "f2") { id in ("p", id == "f2" ? "b.pdf" : "wrong") }
        let ticket = await h.begin(operation)
        await h.succeed(ticket)

        XCTAssertEqual(operation, ActivityOperation(itemID: "f2", parentID: "p", name: "b.pdf", transfer: .download, issues: []))
        XCTAssertEqual(h.last?.transfers, [
            TransferRecord(id: ticket.id, itemID: "f2", parentID: "p", name: "b.pdf", direction: .download,
                           state: .completed, startedAt: t0, finishedAt: t0),
        ])
    }

    func testA4OperationsWithoutContentWriteNothingOnSuccess() async throws {
        let h = await RecorderBench()
        let rename = try XCTUnwrap(ActivityOperation.modify(
            id: "f1", parentID: "p", name: "new.txt", changes: FpModify(newParent: nil, newName: "new.txt", content: false)
        ))

        for operation in [ActivityOperation.create(parentID: "p", name: "folder", hasContent: false), rename,
                          await ActivityOperation.delete(id: "f1") { _ in ("p", "a.txt") }] {
            let ticket = await h.begin(operation)
            await h.succeed(ticket, itemID: "f1")
        }
        await h.advance(5_000)

        XCTAssertEqual(h.store.writes.count, 1)
        XCTAssertEqual(h.timing.waitingCount, 0)
    }

    func testA5AModificationMapsToItsOperations() {
        func modify(parent: String? = nil, name: String? = nil, content: Bool = false) -> ActivityOperation? {
            .modify(id: "f1", parentID: "p", name: "n", changes: FpModify(newParent: parent, newName: name, content: content))
        }

        XCTAssertEqual(modify(content: true), ActivityOperation(itemID: "f1", parentID: "p", name: "n", transfer: .upload, issues: [.modifyContent]))
        XCTAssertEqual(modify(name: "n"), ActivityOperation(itemID: "f1", parentID: "p", name: "n", transfer: nil, issues: [.rename]))
        XCTAssertEqual(modify(parent: "p"), ActivityOperation(itemID: "f1", parentID: "p", name: "n", transfer: nil, issues: [.move]))
        XCTAssertEqual(modify(parent: "p", name: "n", content: true),
                       ActivityOperation(itemID: "f1", parentID: "p", name: "n", transfer: .upload, issues: [.modifyContent, .rename, .move]))
        XCTAssertNil(modify())
    }

    // MARK: Edge cases

    func testA6ProgressIsWrittenAtMostEveryHalfSecond() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)
        let sink = ticket.sink(over: SinkSpy())

        for step in 1...20 {
            sink.update(done: UInt64(step * 10), total: 1_000)
            await h.advance(100)
        }

        let progress = h.store.writes.dropFirst(2)
        XCTAssertEqual(progress.map(\.writtenAt), [t0 + 500, t0 + 1_000, t0 + 1_500, t0 + 2_000])
        XCTAssertEqual(progress.map { $0.transfers.map(\.doneBytes) }, [[50], [100], [150], [200]])
    }

    func testA7TheLastProgressIsWrittenAtTheNextTick() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)
        let sink = ticket.sink(over: SinkSpy())
        sink.update(done: 1, total: 9)
        await h.advance(600)

        sink.update(done: 7, total: 9)
        await h.advance(400)

        XCTAssertEqual(h.store.writes.map(\.writtenAt), [t0, t0, t0 + 500, t0 + 1_000])
        XCTAssertEqual(h.last?.transfers.map(\.doneBytes), [7])
    }

    func testA8AnActiveTransferWithoutProgressIsWrittenEveryTwoSeconds() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)

        await h.advance(4_400)

        let active = [TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload, startedAt: t0)]
        XCTAssertEqual(Array(h.store.writes.dropFirst(2)), [
            ActivitySnapshot(writer: "w1", writtenAt: t0 + 2_000, transfers: active),
            ActivitySnapshot(writer: "w1", writtenAt: t0 + 4_000, transfers: active),
        ])
    }

    func testA9TheTimerStopsWithoutAnActiveTransferAndStartsAgain() async {
        let h = await RecorderBench()
        let first = await h.begin(uploadA)
        await h.succeed(first, itemID: "f1")
        let idleFrom = h.store.writes.count

        await h.advance(10_000)
        let idleWrites = h.store.writes.count - idleFrom
        let waitingWhenIdle = h.timing.waitingCount
        _ = await h.begin(.create(parentID: "p", name: "b.txt", hasContent: true))
        await h.advance(2_000)

        XCTAssertEqual(idleWrites, 0)
        XCTAssertEqual(waitingWhenIdle, 0)
        XCTAssertEqual(h.store.writes.dropFirst(idleFrom).map(\.writtenAt), [t0 + 10_000, t0 + 12_000])
    }

    func testA10ProgressAfterTheEndIsIgnored() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)
        let sink = ticket.sink(over: SinkSpy())
        sink.update(done: 70, total: 100)
        await h.fail(ticket, api1002)

        sink.update(done: 100, total: 100)
        let second = await h.begin(.create(parentID: "p", name: "b.txt", hasContent: true))
        await h.advance(500)

        XCTAssertEqual(h.last?.transfers, [
            TransferRecord(id: second.id, itemID: nil, parentID: "p", name: "b.txt", direction: .upload, startedAt: t0),
            TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload, doneBytes: 70,
                           totalBytes: 100, state: .failed, startedAt: t0, finishedAt: t0, errorClass: .other),
        ])
    }

    func testA11TheSinkForwardsToTheInnerSink() async {
        let h = await RecorderBench()
        let inner = SinkSpy()
        let ticket = await h.begin(uploadA)

        ticket.sink(over: inner).update(done: 3, total: 9)
        await h.advance(500)

        XCTAssertEqual(inner.updates, [[3, 9]])
        XCTAssertEqual(h.last?.transfers.map { [$0.doneBytes, $0.totalBytes] }, [[3, 9]])
    }

    func testA12ConcurrentOperationsAreAllRecorded() async {
        let h = await RecorderBench()

        let ids = await withTaskGroup(of: (String, Int).self, returning: [String: Int].self) { group in
            for number in 1...50 {
                group.addTask {
                    let ticket = h.recorder.begin(.create(parentID: "p", name: "f\(number)", hasContent: true))
                    ticket.sink(over: SinkSpy()).update(done: UInt64(number), total: 100)
                    h.recorder.succeed(ticket, itemID: "id\(number)")
                    return (ticket.id, number)
                }
            }
            return await group.reduce(into: [:]) { $0[$1.0] = $1.1 }
        }
        await h.recorder.flush()

        let transfers = h.last?.transfers ?? []
        XCTAssertEqual(ids.count, 50)
        XCTAssertEqual(transfers.count, 50)
        for transfer in transfers {
            let number = ids[transfer.id] ?? -1
            XCTAssertEqual(transfer, TransferRecord(
                id: transfer.id, itemID: "id\(number)", parentID: "p", name: "f\(number)", direction: .upload,
                doneBytes: UInt64(max(number, 0)), totalBytes: 100, state: .completed, startedAt: t0, finishedAt: t0
            ))
        }
        XCTAssertEqual(Set(transfers.map(\.id)), Set(ids.keys))
    }

    func testA13OneWriteCarriesTheProgressOfEveryActiveTransfer() async {
        let h = await RecorderBench()
        let first = await h.begin(uploadA)
        let second = await h.begin(.create(parentID: "p", name: "b.txt", hasContent: true))
        let before = h.store.writes.count

        first.sink(over: SinkSpy()).update(done: 1, total: 10)
        second.sink(over: SinkSpy()).update(done: 2, total: 20)
        await h.advance(500)

        XCTAssertEqual(h.store.writes.count, before + 1)
        XCTAssertEqual(h.last?.transfers.map { [$0.doneBytes, $0.totalBytes] }, [[1, 10], [2, 20]])
    }

    func testA14StartMarksAnotherWritersActiveTransfersInterrupted() async {
        let done = TransferRecord(id: "t2", itemID: "f2", parentID: "p", name: "b", direction: .download, doneBytes: 4,
                                  totalBytes: 4, state: .completed, startedAt: 1_000, finishedAt: 2_000)
        let old = ActivitySnapshot(writer: "old", writtenAt: 5_000, transfers: [
            TransferRecord(id: "t1", itemID: "f1", parentID: "p", name: "a", direction: .upload, doneBytes: 30, totalBytes: 90,
                           state: .active, startedAt: 3_000),
            done,
        ], issues: [issue("f3", "c", .rename)])

        let h = await RecorderBench(existing: old)

        XCTAssertEqual(h.store.writes, [ActivitySnapshot(writer: "w1", writtenAt: t0, transfers: [
            TransferRecord(id: "t1", itemID: "f1", parentID: "p", name: "a", direction: .upload, doneBytes: 30, totalBytes: 90,
                           state: .interrupted, startedAt: 3_000, finishedAt: 5_000),
            done,
        ], issues: [issue("f3", "c", .rename)])])
    }

    func testA15StartKeepsTheSameWritersActiveTransfers() async {
        let active = TransferRecord(id: "t1", itemID: "f1", parentID: "p", name: "a", direction: .upload, startedAt: 3_000)

        let h = await RecorderBench(existing: ActivitySnapshot(writer: "w1", writtenAt: 5_000, transfers: [active]))

        XCTAssertEqual(h.store.writes, [ActivitySnapshot(writer: "w1", writtenAt: t0, transfers: [active])])
    }

    func testA16TheWrittenSnapshotIsWithinTheLimits() async {
        let finished = (1...50).map {
            TransferRecord(id: "t\($0)", itemID: "f\($0)", parentID: "p", name: "n\($0)", direction: .upload, state: .completed,
                           startedAt: 0, finishedAt: Int64($0))
        }
        let issues = (1...200).map { issue(nil, "i\($0)", .create, lastSeen: Int64($0)) }
        let h = await RecorderBench(existing: ActivitySnapshot(writer: "old", writtenAt: 300, transfers: finished, issues: issues))

        let ticket = await h.begin(uploadA)
        await h.fail(ticket, api1002)

        let transfers = h.last?.transfers ?? []
        let written = h.last?.issues ?? []
        XCTAssertEqual(transfers.count, 50)
        XCTAssertEqual(transfers.first?.id, ticket.id)
        XCTAssertEqual(transfers.compactMap(\.finishedAt).min(), 2)
        XCTAssertEqual(written.count, 200)
        XCTAssertEqual(written.first?.name, "a.txt")
        XCTAssertEqual(written.map(\.lastSeen).min(), 2)
    }

    func testA17AnItemThatCannotBeLookedUpIsNamedByItsIdentifier() async {
        let download = await ActivityOperation.download(id: "f9") { _ in throw CoreError.NotFound }
        let delete = await ActivityOperation.delete(id: "f9") { _ in throw CoreError.NotFound }

        XCTAssertEqual(download, ActivityOperation(itemID: "f9", parentID: "", name: "f9", transfer: .download, issues: []))
        XCTAssertEqual(delete, ActivityOperation(itemID: "f9", parentID: "", name: "f9", transfer: nil, issues: [.delete]))
    }

    // MARK: Errors

    func testA18AFailedUploadIsAFailedTransferAndAnIssue() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)
        ticket.sink(over: SinkSpy()).update(done: 10, total: 50)
        await h.advance(300)

        await h.fail(ticket, api1002)

        XCTAssertEqual(h.last, ActivitySnapshot(writer: "w1", writtenAt: t0 + 300, transfers: [
            TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload, doneBytes: 10,
                           totalBytes: 50, state: .failed, startedAt: t0, finishedAt: t0 + 300, errorClass: .other),
        ], issues: [
            IssueRecord(itemID: nil, parentID: "p", name: "a.txt", operation: .create, errorClass: .other, nasCode: 1002,
                        action: .reveal, firstSeen: t0 + 300, lastSeen: t0 + 300),
        ]))
    }

    func testA19TheSameKeyFailingAgainUpdatesTheOneIssue() async {
        let h = await RecorderBench()
        let first = await h.begin(uploadA)
        await h.fail(first, api1002)
        await h.advance(1_000)

        let second = await h.begin(uploadA)
        await h.fail(second, QuotaError())

        XCTAssertEqual(h.last?.issues, [
            IssueRecord(itemID: nil, parentID: "p", name: "a.txt", operation: .create, errorClass: .quota, nasCode: nil,
                        action: .retry, firstSeen: t0, lastSeen: t0 + 1_000),
        ])
        XCTAssertEqual(h.last?.transfers.map(\.errorClass), [.quota, .other])
        XCTAssertEqual(h.last?.transfers.map(\.state), [.failed, .failed])
    }

    func testA20ALaterSuccessRemovesTheIssueOfThatKeyOnly() async {
        let other = issue(nil, "b.txt", .create)
        let h = await RecorderBench(existing: ActivitySnapshot(writer: "old", writtenAt: 9, issues: [other]))
        let failed = await h.begin(uploadA)
        await h.fail(failed, api1002)
        let withIssue = h.last?.issues.map(\.name)

        let retried = await h.begin(uploadA)
        await h.succeed(retried, itemID: "f1")

        XCTAssertEqual(withIssue, ["a.txt", "b.txt"])
        XCTAssertEqual(h.last?.issues, [other])
    }

    func testA21ASuccessRemovesOnlyTheIssuesOfItsOperations() async throws {
        let rename = issue("f1", "bad:name", .rename)
        let h = await RecorderBench(existing: ActivitySnapshot(writer: "old", writtenAt: 9, issues: [rename]))
        func modify(name: String?, parent: String?) throws -> ActivityOperation {
            try XCTUnwrap(.modify(id: "f1", parentID: "p", name: "good", changes: FpModify(newParent: parent, newName: name, content: true)))
        }

        let content = await h.begin(try modify(name: nil, parent: nil))
        await h.succeed(content)
        let afterContent = h.last?.issues
        let all = await h.begin(try modify(name: "good", parent: "p"))
        await h.succeed(all)

        XCTAssertEqual(afterContent, [rename])
        XCTAssertEqual(h.last?.issues, [])
    }

    func testA22ACombinedModificationFailsAsItsFirstOperation() async throws {
        let h = await RecorderBench()
        let operation = try XCTUnwrap(ActivityOperation.modify(
            id: "f1", parentID: "p2", name: "new", changes: FpModify(newParent: "p2", newName: "new", content: true)
        ))

        let ticket = await h.begin(operation)
        await h.fail(ticket, CoreError.NotPermitted)

        XCTAssertEqual(h.last?.issues, [
            IssueRecord(itemID: "f1", parentID: "p2", name: "new", operation: .modifyContent, errorClass: .other, nasCode: nil,
                        action: .reveal, firstSeen: t0, lastSeen: t0),
        ])
    }

    func testA23ADeleteRemovesEveryIssueOfTheItemAndAFailedDeleteIsAnIssue() async {
        let kept = issue("f2", "b", .rename)
        let h = await RecorderBench(existing: ActivitySnapshot(writer: "old", writtenAt: 9, issues: [
            issue("f1", "a", .rename), issue("f1", "a", .modifyContent), kept,
        ]))

        let deleted = await h.begin(await .delete(id: "f1") { _ in ("p", "a") })
        await h.succeed(deleted)
        let afterDelete = h.last?.issues
        let refused = await h.begin(await .delete(id: "f2") { _ in ("p", "b") })
        await h.fail(refused, api1002)

        XCTAssertEqual(afterDelete, [kept])
        XCTAssertEqual(h.last?.issues, [
            IssueRecord(itemID: "f2", parentID: "p", name: "b", operation: .delete, errorClass: .other, nasCode: 1002,
                        action: .reveal, firstSeen: t0, lastSeen: t0),
            kept,
        ])
        XCTAssertEqual(h.last?.transfers, [])
    }

    func testA24AFailedDownloadIsNotAnIssue() async {
        let h = await RecorderBench()

        let ticket = await h.begin(await .download(id: "f2") { _ in ("p", "b.pdf") })
        await h.fail(ticket, api1002)

        XCTAssertEqual(h.last?.transfers, [
            TransferRecord(id: ticket.id, itemID: "f2", parentID: "p", name: "b.pdf", direction: .download, state: .failed,
                           startedAt: t0, finishedAt: t0, errorClass: .other),
        ])
        XCTAssertEqual(h.last?.issues, [])
    }

    func testA25CancelledAndConnectionErrorsInterruptAndLeaveTheIssuesAlone() async {
        let earlier = issue(nil, "a.txt", .create)
        for error in notIssues {
            let h = await RecorderBench(existing: ActivitySnapshot(writer: "old", writtenAt: 9, issues: [earlier]))
            let ticket = await h.begin(uploadA)
            await h.advance(1_000)

            await h.fail(ticket, error)

            XCTAssertEqual(h.last, ActivitySnapshot(writer: "w1", writtenAt: t0 + 1_000, transfers: [
                TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload, state: .interrupted,
                               startedAt: t0, finishedAt: t0 + 1_000),
            ], issues: [earlier]), "\(type(of: error))")
        }
    }

    func testA26TheClassification() {
        let other = IssueVerdict(errorClass: .other, nasCode: nil, action: .reveal)

        XCTAssertEqual(IssueVerdict.classify(api1002), IssueVerdict(errorClass: .other, nasCode: 1002, action: .reveal))
        XCTAssertEqual(IssueVerdict.classify(CoreError.QuotaExceeded), IssueVerdict(errorClass: .quota, action: .retry))
        XCTAssertEqual(IssueVerdict.classify(CoreError.IllegalName), IssueVerdict(errorClass: .illegalName, action: .rename))
        XCTAssertEqual(IssueVerdict.classify(CoreError.PermissionDenied), IssueVerdict(errorClass: .permission, action: .reveal))
        XCTAssertEqual(IssueVerdict.classify(CoreError.UploadLocked), IssueVerdict(errorClass: .locked, action: .reveal))
        for error: Error in [CoreError.NotAFile, CoreError.NotPermitted, CoreError.Internal(detail: "d"),
                             NSError(domain: "other.domain", code: 7), NSFileProviderError(.noSuchItem)] {
            XCTAssertEqual(IssueVerdict.classify(error), other, "\(error)")
        }
        for error: Error in notIssues + [CoreError.NotFound, CoreError.AnchorExpired, CoreError.InvalidAnchor] {
            XCTAssertNil(IssueVerdict.classify(error), "\(error)")
        }
    }

    func testA27AFailingStoreNeverFailsAnOperation() async {
        let h = await RecorderBench()
        let inner = SinkSpy()
        h.store.failWrites(.max)

        let ticket = await h.begin(uploadA)
        ticket.sink(over: inner).update(done: 5, total: 5)
        await h.advance(500)
        await h.succeed(ticket, itemID: "f1")
        let linesWhileFailing = h.log.lines
        let writesWhileFailing = h.store.writes.count
        h.store.failWrites(0)
        let next = await h.begin(.create(parentID: "p", name: "b.txt", hasContent: true))

        XCTAssertEqual(inner.updates, [[5, 5]])
        XCTAssertEqual(linesWhileFailing, ["cannot write activity: NSPOSIXErrorDomain 5"])
        XCTAssertEqual(writesWhileFailing, 1)
        XCTAssertEqual(h.last, ActivitySnapshot(writer: "w1", writtenAt: t0 + 500, transfers: [
            TransferRecord(id: next.id, itemID: nil, parentID: "p", name: "b.txt", direction: .upload, startedAt: t0 + 500),
            TransferRecord(id: ticket.id, itemID: "f1", parentID: "p", name: "a.txt", direction: .upload, doneBytes: 5,
                           totalBytes: 5, state: .completed, startedAt: t0, finishedAt: t0 + 500),
        ]))
        XCTAssertEqual(h.log.lines, ["cannot write activity: NSPOSIXErrorDomain 5", "activity write recovered"])
    }

    func testA28AFailedWriteIsTriedAgainAtTheNextTick() async {
        let h = await RecorderBench()
        let ticket = await h.begin(uploadA)
        h.store.failWrites(1)
        let folder = await h.begin(.create(parentID: "p", name: "folder", hasContent: false))
        await h.fail(folder, api1002)
        let afterFailure = h.store.writes.count

        await h.advance(500)

        XCTAssertEqual(afterFailure, 2)
        XCTAssertEqual(Array(h.store.writes.dropFirst(2)), [ActivitySnapshot(writer: "w1", writtenAt: t0 + 500, transfers: [
            TransferRecord(id: ticket.id, itemID: nil, parentID: "p", name: "a.txt", direction: .upload, startedAt: t0),
        ], issues: [
            IssueRecord(itemID: nil, parentID: "p", name: "folder", operation: .create, errorClass: .other, nasCode: 1002,
                        action: .reveal, firstSeen: t0, lastSeen: t0),
        ])])
    }
}
