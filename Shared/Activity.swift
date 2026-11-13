import Foundation

/// Why the NAS refused an operation, as far as the core can tell (design 2611.0009).
public enum ErrorClass: String, Codable, Sendable, CaseIterable {
    case quota, illegalName, permission, locked, other
}

public enum TransferDirection: String, Codable, Sendable {
    case upload, download
}

public enum TransferState: String, Codable, Sendable {
    case active, completed, failed, interrupted
}

/// One upload or download of file content. Times are Unix milliseconds.
public struct TransferRecord: Codable, Equatable, Sendable, Identifiable {
    public var id: String
    /// nil for a new file until its upload succeeds.
    public var itemID: String?
    public var parentID: String
    public var name: String
    public var direction: TransferDirection
    public var doneBytes: UInt64
    public var totalBytes: UInt64
    public var state: TransferState
    public var startedAt: Int64
    public var finishedAt: Int64?
    /// Only for `failed`.
    public var errorClass: ErrorClass?

    public init(
        id: String, itemID: String?, parentID: String, name: String, direction: TransferDirection,
        doneBytes: UInt64 = 0, totalBytes: UInt64 = 0, state: TransferState = .active,
        startedAt: Int64, finishedAt: Int64? = nil, errorClass: ErrorClass? = nil
    ) {
        self.id = id
        self.itemID = itemID
        self.parentID = parentID
        self.name = name
        self.direction = direction
        self.doneBytes = doneBytes
        self.totalBytes = totalBytes
        self.state = state
        self.startedAt = startedAt
        self.finishedAt = finishedAt
        self.errorClass = errorClass
    }
}

public enum IssueOperation: String, Codable, Sendable {
    case create, modifyContent, rename, move, delete
}

public enum IssueAction: String, Codable, Sendable {
    case retry, rename, reveal
}

/// One item that could not be sent to the NAS. Times are Unix milliseconds.
public struct IssueRecord: Codable, Equatable, Sendable {
    public var itemID: String?
    public var parentID: String
    public var name: String
    public var operation: IssueOperation
    public var errorClass: ErrorClass
    /// Only for `other`, so that the user can report it.
    public var nasCode: Int64?
    public var action: IssueAction
    public var firstSeen: Int64
    public var lastSeen: Int64

    public init(
        itemID: String?, parentID: String, name: String, operation: IssueOperation, errorClass: ErrorClass,
        nasCode: Int64? = nil, action: IssueAction, firstSeen: Int64, lastSeen: Int64
    ) {
        self.itemID = itemID
        self.parentID = parentID
        self.name = name
        self.operation = operation
        self.errorClass = errorClass
        self.nasCode = nasCode
        self.action = action
        self.firstSeen = firstSeen
        self.lastSeen = lastSeen
    }

    /// The same item and operation fail again: one issue, not two.
    public var key: String {
        "\(itemID ?? "\(parentID)/\(name)")#\(operation.rawValue)"
    }
}

/// The content of `activity.json`. Only the extension writes it; the HostApp only reads it.
public struct ActivitySnapshot: Codable, Equatable, Sendable {
    public static let currentVersion = 1
    public static let finishedTransferLimit = 50
    public static let issueLimit = 200

    public var version: Int
    /// A UUID that the extension process makes at its start.
    public var writer: String
    public var writtenAt: Int64
    public var transfers: [TransferRecord]
    public var issues: [IssueRecord]

    public init(writer: String, writtenAt: Int64, transfers: [TransferRecord] = [], issues: [IssueRecord] = []) {
        version = Self.currentVersion
        self.writer = writer
        self.writtenAt = writtenAt
        self.transfers = transfers
        self.issues = issues
    }

    /// Every active transfer, the newest finished ones and the issues seen last, each up to its limit.
    public func trimmed() -> ActivitySnapshot {
        var copy = self
        let finished = transfers.filter { $0.state != .active }
            .sorted { ($0.finishedAt ?? $0.startedAt) > ($1.finishedAt ?? $1.startedAt) }
            .prefix(Self.finishedTransferLimit)
        copy.transfers = transfers.filter { $0.state == .active } + finished
        copy.issues = Array(issues.sorted { $0.lastSeen > $1.lastSeen }.prefix(Self.issueLimit))
        return copy
    }
}

public protocol ActivityReading: Sendable {
    /// nil when there is no file, or it cannot be read as the current version.
    func read() -> ActivitySnapshot?
}

public protocol ActivityWriting: Sendable {
    func write(_ snapshot: ActivitySnapshot) throws
}
