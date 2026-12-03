import Foundation
import Shared

/// The external systems `HostController` uses (spec 2611.0007, Interface Contract).

protocol CoreFacade: AnyObject, Sendable {
    func signIn(otp: String?) async throws -> SignInResult
    func pollOnce() async throws -> PollSummary
    func reconcileIfDue() async throws -> UInt32?
    /// The quota of the account's home; nil when the NAS does not report one.
    func storageQuota() async throws -> StorageQuota?
    func setRelayPolicy(_ choice: RelayChoice)
    func networkChanged()
    func shutdown() async
    /// Every address this core may connect to: the relay's allow-list.
    func relayTargets() async -> [RelayTarget]
}

/// Where the relay reads its allow-list, again for each connection.
protocol RelayTargetSource: AnyObject, Sendable {
    func relayTargets() async -> [RelayTarget]
}

/// The loopback CONNECT relay for the extension (spec 2611.0008).
protocol RelayHosting: AnyObject, Sendable {
    /// Returns the port once the listener is ready and `relay.json` is written.
    func start(targets: RelayTargetSource) async throws -> UInt16
    /// Closes the listener and every session; deletes `relay.json` only while it holds this
    /// relay's token.
    func stop()
}

struct TrafficTotals: Equatable, Sendable {
    var up: UInt64
    var down: UInt64
}

/// The bytes the extension moved through the relay since the counter was created; the totals
/// only grow. Readable from any thread.
protocol TrafficCounting: AnyObject, Sendable {
    var totals: TrafficTotals { get }
}

protocol RandomSource: Sendable {
    func bytes(_ count: Int) -> [UInt8]
}

protocol DomainManaging: Sendable {
    func add(_ id: String, displayName: String) async throws
    func remove(_ id: String) async throws
    func domainIDs() async throws -> [String]
    func isUserEnabled(_ id: String) async throws -> Bool
    func userVisibleURL(_ id: String) async throws -> URL
    func signalWorkingSet(_ id: String) async throws
    /// A temporary disconnection: the system stops giving changes to the extension.
    func disconnect(_ id: String, reason: String) async throws
    func reconnect(_ id: String) async throws
    /// The system tries again the operations that wait because of this error.
    func signalErrorResolved(_ id: String, _ kind: ResolvableError) async throws
    /// Where the user sees the item `itemID` (a core id) of the domain.
    func itemURL(_ id: String, itemID: String) async throws -> URL
}

/// The errors after which the system holds an operation until `signalErrorResolved`
/// (design 2611.0009). The order of the cases is the order in which signals are sent.
enum ResolvableError: String, CaseIterable, Sendable {
    case notAuthenticated, serverUnreachable, insufficientQuota, cannotSynchronize
}

protocol CoreFactory: Sendable {
    func make(config: CoreConfig, secrets: Secrets?) throws -> CoreFacade
}

protocol FolderProbe: Sendable {
    func isListable(_ url: URL) -> Bool
    func exists(_ url: URL) -> Bool
}

/// Each value is one path change; true = satisfied.
protocol NetworkMonitoring: Sendable {
    var updates: AsyncStream<Bool> { get }
}

enum SystemEvent: Equatable {
    case didWake, didBecomeActive
}

protocol SystemEvents: Sendable {
    var events: AsyncStream<SystemEvent> { get }
}

protocol Sleeper: Sendable {
    func sleep(seconds: Double) async throws
    var now: Date { get }
}

extension Sleeper {
    /// `now` as the activity records count time.
    var unixMilliseconds: Int64 {
        Int64((now.timeIntervalSince1970 * 1000).rounded())
    }
}

protocol HostLogging: Sendable {
    func info(_ message: String)
    func warn(_ message: String)
}

/// `SMAppService.mainApp`; errors are only logged.
protocol LoginItemManaging: Sendable {
    func register() throws
    func unregister() throws
}

/// Whether macOS denies this app the local network for `host:port` (Local Network privacy).
protocol LocalNetworkChecking: Sendable {
    func isDenied(host: String, port: UInt16) async -> Bool
}

/// Shows a folder in Finder.
protocol FolderRevealing: Sendable {
    func reveal(_ folder: URL)
}

/// System notifications for the states that need the user. Both calls return at once.
protocol UserNotifying: Sendable {
    func post(_ notice: AttentionNotice)
    /// Removes the delivered notification of `notice`; does nothing when there is none.
    func withdraw(_ notice: AttentionNotice)
}

protocol LocalDataCleaning: Sendable {
    func deleteStoreFiles() throws
    func deleteActivityFile() throws
    func deleteSpikeKeychainItem() throws
}

struct RegisterReport: Equatable {
    let retries: Int
    let waited: Int
}

struct RemoveReport: Equatable {
    let recoveries: Int
    let waited: Int
}

enum HostState: Equatable {
    case signedOut, registering, needsEnable, running(lastSync: Date?), offline
    case needsSignIn, needsRelayConsent, needsCertificateTrust(expected: String?, actual: String)
    case signingOut, error(HostFailure)
    /// The user paused the sync: the domain is disconnected and nothing polls.
    case paused
}

enum HostFailure: Equatable {
    case registerFailed(retries: Int, waited: Int), removeFailed(recoveries: Int, waited: Int), unreachable
}

extension HostState {
    /// Scheduled polling runs only in these states.
    var polls: Bool {
        switch self {
        case .running, .error(.unreachable): true
        default: false
        }
    }

    /// A network change or wake-up may poll at once in these states.
    var pollsOnNetworkChange: Bool {
        polls || self == .offline
    }

    /// The domain is registered and connected. Only these states can pause, and only in these
    /// states the HostApp sends `signalErrorResolved`.
    var syncs: Bool {
        polls || self == .offline
    }
}

/// The Rust variant name of a `CoreError`, for logs and command-line results.
func variantName(_ error: CoreError) -> String {
    error.variantName
}

/// `CoreError` variant names, or `NSError<code>` for anything else.
func reasonName(_ error: Error) -> String {
    if let core = error as? CoreError {
        return core.variantName
    }
    if let relay = error as? RelayFailure {
        return relay.rawValue
    }
    if let keychain = error as? KeychainError {
        return "KeychainError\(keychain.status)"
    }
    return "NSError\((error as NSError).code)"
}

/// Every 2 characters joined by `:`; case unchanged.
func formatFingerprint(_ hex: String) -> String {
    var pairs: [String] = []
    var index = hex.startIndex
    while index < hex.endIndex {
        let next = hex.index(index, offsetBy: 2, limitedBy: hex.endIndex) ?? hex.endIndex
        pairs.append(String(hex[index..<next]))
        index = next
    }
    return pairs.joined(separator: ":")
}
