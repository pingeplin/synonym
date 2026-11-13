import FileProvider
import Shared

/// What one extension operation means for `activity.json` (spec 2611.0010).
struct ActivityOperation: Equatable, Sendable {
    /// The parent and the name of a known item.
    typealias Lookup = @Sendable (String) async throws -> (parentID: String, name: String)

    var itemID: String?
    var parentID: String
    var name: String
    /// nil when the operation moves no content.
    var transfer: TransferDirection?
    /// A failure is recorded as the first; a success resolves all. Empty for a download.
    var issues: [IssueOperation]

    static func download(id: String, lookup: Lookup) async -> ActivityOperation {
        await known(id: id, lookup: lookup, transfer: .download, issues: [])
    }

    static func delete(id: String, lookup: Lookup) async -> ActivityOperation {
        await known(id: id, lookup: lookup, transfer: nil, issues: [.delete])
    }

    static func create(parentID: String, name: String, hasContent: Bool) -> ActivityOperation {
        ActivityOperation(itemID: nil, parentID: parentID, name: name, transfer: hasContent ? .upload : nil, issues: [.create])
    }

    /// nil when `changes` has nothing that `SynCore` acts on.
    static func modify(id: String, parentID: String, name: String, changes: FpModify) -> ActivityOperation? {
        var issues: [IssueOperation] = []
        if changes.content { issues.append(.modifyContent) }
        if changes.newName != nil { issues.append(.rename) }
        if changes.newParent != nil { issues.append(.move) }
        guard !issues.isEmpty else { return nil }
        return ActivityOperation(itemID: id, parentID: parentID, name: name, transfer: changes.content ? .upload : nil, issues: issues)
    }

    /// The system gives only the identifier; an item that cannot be looked up is shown by it.
    private static func known(id: String, lookup: Lookup, transfer: TransferDirection?, issues: [IssueOperation]) async -> ActivityOperation {
        let found = try? await lookup(id)
        return ActivityOperation(itemID: id, parentID: found?.parentID ?? "", name: found?.name ?? id, transfer: transfer, issues: issues)
    }

    fileprivate func issue(_ operation: IssueOperation, _ verdict: IssueVerdict, at now: Int64) -> IssueRecord {
        IssueRecord(
            itemID: itemID, parentID: parentID, name: name, operation: operation, errorClass: verdict.errorClass,
            nasCode: verdict.errorClass == .other ? verdict.nasCode : nil, action: verdict.action, firstSeen: now, lastSeen: now
        )
    }

    fileprivate var issueKeys: Set<String> {
        Set(issues.map { issue($0, IssueVerdict(errorClass: .other, action: .reveal), at: 0).key })
    }
}

/// Why an error is an issue for the user, and what the user can do.
struct IssueVerdict: Equatable, Sendable {
    var errorClass: ErrorClass
    var nasCode: Int64?
    var action: IssueAction

    init(errorClass: ErrorClass, nasCode: Int64? = nil, action: IssueAction) {
        self.errorClass = errorClass
        self.nasCode = nasCode
        self.action = action
    }
}

/// nil: not an issue (cancelled, or the state of the whole connection).
typealias ErrorClassifier = @Sendable (Error) -> IssueVerdict?

extension IssueVerdict {
    /// Until `Shared/ActivityErrorClass.swift` (design 2611.0009, track T1) is merged.
    static func provisional(_ error: Error) -> IssueVerdict? {
        if let core = error as? CoreError {
            return provisional(core)
        }
        if error is CancellationError {
            return nil
        }
        let ns = error as NSError
        switch (ns.domain, ns.code) {
        case (NSCocoaErrorDomain, NSUserCancelledError),
             (NSFileProviderErrorDomain, NSFileProviderError.Code.notAuthenticated.rawValue),
             (NSFileProviderErrorDomain, NSFileProviderError.Code.serverUnreachable.rawValue):
            return nil
        default:
            return IssueVerdict(errorClass: .other, action: .reveal)
        }
    }

    /// No wildcard: a new `CoreError` variant must be classified here or by T1's function.
    private static func provisional(_ error: CoreError) -> IssueVerdict? {
        switch error {
        case .Cancelled, .NotAuthenticated, .OtpRequired, .OtpInvalid, .RelayConsentRequired, .ServerUnreachable,
             .CertificateUntrusted, .CertificateChanged:
            nil
        case .Api(let code, _):
            IssueVerdict(errorClass: .other, nasCode: code, action: .reveal)
        case .NotFound, .NotAFile, .NotPermitted, .AnchorExpired, .InvalidAnchor, .Internal:
            IssueVerdict(errorClass: .other, action: .reveal)
        }
    }
}

/// The transfers and the issues, and the rules that change them. No time and no I/O.
struct ActivityLedger {
    enum Outcome {
        case succeeded(itemID: String?)
        /// nil: interrupted, not an issue.
        case failed(IssueVerdict?)
    }

    private(set) var transfers: [TransferRecord] = []
    private(set) var issues: [IssueRecord] = []

    var hasActiveTransfer: Bool {
        transfers.contains { $0.state == .active }
    }

    /// Takes over the file of an earlier process: what it left active can no longer be running.
    mutating func adopt(_ previous: ActivitySnapshot, writer: String) {
        transfers = previous.transfers
        issues = previous.issues
        if previous.writer != writer {
            for index in transfers.indices where transfers[index].state == .active {
                transfers[index].state = .interrupted
                transfers[index].finishedAt = previous.writtenAt
            }
        }
        trim()
    }

    mutating func begin(id: String, _ operation: ActivityOperation, at now: Int64) {
        guard let direction = operation.transfer else { return }
        transfers.append(TransferRecord(
            id: id, itemID: operation.itemID, parentID: operation.parentID, name: operation.name, direction: direction, startedAt: now
        ))
    }

    mutating func progress(id: String, done: UInt64, total: UInt64) {
        guard let index = transfers.firstIndex(where: { $0.id == id && $0.state == .active }) else { return }
        transfers[index].doneBytes = done
        transfers[index].totalBytes = total
    }

    mutating func finish(id: String, _ operation: ActivityOperation, _ outcome: Outcome, at now: Int64) {
        if let index = transfers.firstIndex(where: { $0.id == id && $0.state == .active }) {
            transfers[index].finishedAt = now
            switch outcome {
            case .succeeded(let itemID):
                transfers[index].state = .completed
                transfers[index].itemID = itemID ?? transfers[index].itemID
            case .failed(let verdict):
                transfers[index].state = verdict == nil ? .interrupted : .failed
                transfers[index].errorClass = verdict?.errorClass
            }
        }
        switch outcome {
        case .succeeded:
            resolve(operation)
        case .failed(let verdict):
            if let verdict, let first = operation.issues.first {
                raise(operation.issue(first, verdict, at: now))
            }
        }
        trim()
    }

    /// Within the limits of `activity.json`: active transfers first, then the newest finished ones.
    func snapshot(writer: String, at now: Int64) -> ActivitySnapshot {
        ActivitySnapshot(writer: writer, writtenAt: now, transfers: transfers, issues: issues).trimmed()
    }

    private mutating func resolve(_ operation: ActivityOperation) {
        if operation.issues.contains(.delete) {
            issues.removeAll { $0.itemID == operation.itemID }
        } else {
            let keys = operation.issueKeys
            issues.removeAll { keys.contains($0.key) }
        }
    }

    private mutating func raise(_ issue: IssueRecord) {
        guard let index = issues.firstIndex(where: { $0.key == issue.key }) else {
            issues.append(issue)
            return
        }
        issues[index].lastSeen = issue.lastSeen
        issues[index].errorClass = issue.errorClass
        issues[index].nasCode = issue.nasCode
        issues[index].action = issue.action
    }

    private mutating func trim() {
        let trimmed = snapshot(writer: "", at: 0)
        transfers = trimmed.transfers
        issues = trimmed.issues
    }
}

protocol ActivityTiming: Sendable {
    var now: Date { get }
    /// Calls `action` once, `seconds` from now.
    func schedule(after seconds: Double, _ action: @escaping @Sendable () -> Void)
}

struct SystemActivityTiming: ActivityTiming {
    var now: Date { Date() }

    func schedule(after seconds: Double, _ action: @escaping @Sendable () -> Void) {
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + seconds, execute: action)
    }
}

/// One recorded operation, from `ActivityRecorder.begin` to `succeed` or `fail`.
final class ActivityTicket: Sendable {
    let id: String
    fileprivate let operation: ActivityOperation
    fileprivate let tally = ProgressTally()

    fileprivate init(id: String, operation: ActivityOperation) {
        self.id = id
        self.operation = operation
    }

    func sink(over inner: ProgressSink) -> ProgressSink {
        TallyingProgressSink(tally: tally, inner: inner)
    }
}

/// The only writer of `activity.json`. Every call returns at once: the work runs on a serial
/// queue, so a transfer never waits for the file, and a write that fails is only logged.
final class ActivityRecorder: @unchecked Sendable {
    static let progressInterval = 0.5
    static let heartbeatInterval = 2.0

    private let writer: String
    private let store: ActivityReading & ActivityWriting
    private let timing: ActivityTiming
    private let classify: ErrorClassifier
    private let log: @Sendable (String) -> Void
    private let queue = DispatchQueue(label: "tech.radiw.synonym.activity", qos: .utility)

    private var ledger = ActivityLedger()
    private var tallies: [String: ProgressTally] = [:]
    private var written: [TransferRecord] = []
    private var lastAttempt: Int64 = 0
    private var failing = false
    private var tickPending = false

    init(
        writer: String = UUID().uuidString, store: ActivityReading & ActivityWriting, timing: ActivityTiming,
        classify: @escaping ErrorClassifier, log: @escaping @Sendable (String) -> Void
    ) {
        self.writer = writer
        self.store = store
        self.timing = timing
        self.classify = classify
        self.log = log
        queue.async { [self] in
            if let previous = store.read() {
                ledger.adopt(previous, writer: writer)
            }
            write()
        }
    }

    func begin(_ operation: ActivityOperation) -> ActivityTicket {
        let ticket = ActivityTicket(id: UUID().uuidString, operation: operation)
        queue.async { [self] in
            change { ledger.begin(id: ticket.id, operation, at: $0) }
            if operation.transfer != nil {
                tallies[ticket.id] = ticket.tally
                scheduleTick()
            }
        }
        return ticket
    }

    func succeed(_ ticket: ActivityTicket, itemID: String?) {
        finish(ticket, .succeeded(itemID: itemID))
    }

    func fail(_ ticket: ActivityTicket, _ error: Error) {
        finish(ticket, .failed(classify(error)))
    }

    /// Returns when everything queued before it is done.
    func flush() async {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume() }
        }
    }

    private func finish(_ ticket: ActivityTicket, _ outcome: ActivityLedger.Outcome) {
        queue.async { [self] in
            change { ledger.finish(id: ticket.id, ticket.operation, outcome, at: $0) }
            tallies[ticket.id] = nil
        }
    }

    private var now: Int64 {
        Int64((timing.now.timeIntervalSince1970 * 1000).rounded())
    }

    /// Writes at once when `body` changes a transfer or an issue.
    private func change(_ body: (Int64) -> Void) {
        readTallies()
        let before = (ledger.transfers, ledger.issues)
        body(now)
        if before != (ledger.transfers, ledger.issues) {
            write()
        }
    }

    private func readTallies() {
        for (id, tally) in tallies {
            let counts = tally.current
            ledger.progress(id: id, done: counts.done, total: counts.total)
        }
    }

    private func scheduleTick() {
        guard !tickPending else { return }
        tickPending = true
        timing.schedule(after: Self.progressInterval) { [self] in
            queue.async { self.tick() }
        }
    }

    private func tick() {
        tickPending = false
        guard ledger.hasActiveTransfer else { return }
        readTallies()
        let snapshot = ledger.snapshot(writer: writer, at: now)
        let heartbeatDue = snapshot.writtenAt - lastAttempt >= Int64(Self.heartbeatInterval * 1000)
        if failing || heartbeatDue || snapshot.transfers != written {
            write(snapshot)
        }
        scheduleTick()
    }

    private func write() {
        write(ledger.snapshot(writer: writer, at: now))
    }

    private func write(_ snapshot: ActivitySnapshot) {
        lastAttempt = snapshot.writtenAt
        do {
            try store.write(snapshot)
            written = snapshot.transfers
            if failing {
                log("activity write recovered")
            }
            failing = false
        } catch {
            if !failing {
                let reason = error as NSError
                log("cannot write activity: \(reason.domain) \(reason.code)")
            }
            failing = true
        }
    }
}
