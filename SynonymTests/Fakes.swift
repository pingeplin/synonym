import Combine
import FileProvider
import Foundation
import Shared

/// Fast-forwarded time. `sleep` suspends until `advance` reaches its wake time.
final class FakeClock: Sleeper, @unchecked Sendable {
    static let origin = Date(timeIntervalSince1970: 1_800_000_000)

    private struct Sleeping {
        let id: Int
        let wake: Double
        let continuation: CheckedContinuation<Void, Error>
    }

    private(set) var seconds: Double = 0
    private var sleeping: [Sleeping] = []
    private var nextID = 0

    var now: Date {
        Self.origin.addingTimeInterval(seconds)
    }

    func date(_ seconds: Double) -> Date {
        Self.origin.addingTimeInterval(seconds)
    }

    @MainActor
    func sleep(seconds delay: Double) async throws {
        let id = nextID
        nextID += 1
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                if Task.isCancelled {
                    continuation.resume(throwing: CancellationError())
                } else {
                    sleeping.append(Sleeping(id: id, wake: seconds + max(0, delay), continuation: continuation))
                }
            }
        } onCancel: {
            Task { @MainActor in self.cancel(id) }
        }
    }

    @MainActor
    private func cancel(_ id: Int) {
        guard let index = sleeping.firstIndex(where: { $0.id == id }) else { return }
        sleeping.remove(at: index).continuation.resume(throwing: CancellationError())
    }

    @MainActor
    private func wakeEarliest(upTo limit: Double) -> Bool {
        guard let next = sleeping.filter({ $0.wake <= limit }).min(by: { ($0.wake, $0.id) < ($1.wake, $1.id) }) else {
            return false
        }
        sleeping.removeAll { $0.id == next.id }
        seconds = max(seconds, next.wake)
        next.continuation.resume()
        return true
    }

    /// Lets every ready task run, waking sleepers that are already due.
    @MainActor
    func settle() async {
        repeat {
            for _ in 0..<200 {
                await Task.yield()
            }
        } while wakeEarliest(upTo: seconds)
    }

    @MainActor
    func advance(to target: Double) async {
        await settle()
        while wakeEarliest(upTo: target) {
            await settle()
        }
        seconds = max(seconds, target)
        await settle()
    }
}

/// Sleeps on a `FakeClock`, but its `now` is `skew` seconds away from that clock, as after a
/// change of the system time.
final class SkewedSleeper: Sleeper, @unchecked Sendable {
    private let clock: FakeClock
    var skew: Double = 0

    init(clock: FakeClock) {
        self.clock = clock
    }

    @MainActor
    func sleep(seconds: Double) async throws {
        try await clock.sleep(seconds: seconds)
    }

    var now: Date {
        clock.now.addingTimeInterval(skew)
    }
}

/// Every fake writes here, so tests can check the order of calls across fakes.
final class CallLog: @unchecked Sendable {
    struct Entry: Equatable {
        let name: String
        let at: Double
    }

    private let clock: FakeClock
    private(set) var entries: [Entry] = []

    init(clock: FakeClock) {
        self.clock = clock
    }

    func record(_ name: String) {
        entries.append(Entry(name: name, at: clock.seconds))
    }

    var names: [String] {
        entries.map(\.name)
    }

    func count(_ name: String) -> Int {
        entries.filter { $0.name == name }.count
    }

    func times(_ name: String) -> [Double] {
        entries.filter { $0.name == name }.map(\.at)
    }

    /// Whether `expected` appears in this order, possibly with other calls between.
    func contains(inOrder expected: [String]) -> Bool {
        var remaining = expected[...]
        for name in names where name == remaining.first {
            remaining = remaining.dropFirst()
        }
        return remaining.isEmpty
    }

    func index(of name: String) -> Int? {
        names.firstIndex(of: name)
    }
}

func summary(journalAdded: UInt32 = 0, route: ConnectionRoute? = nil) -> PollSummary {
    PollSummary(journalAdded: journalAdded, requests: 1, failedViews: 0, route: route)
}

final class FakeCore: CoreFacade, @unchecked Sendable {
    private let log: CallLog
    private let clock: FakeClock

    var signInResults: [Result<SignInResult, Error>] = []
    var pollResults: [Result<PollSummary, Error>] = []
    var reconcileResults: [Result<UInt32?, Error>] = []
    /// What `relayTargets` returns.
    var relayTargetList: [RelayTarget] = []
    /// The next `storageQuota` results; `quota` when this is empty.
    var quotaResults: [Result<StorageQuota?, Error>] = []
    var quota: StorageQuota?
    /// Fast-forwarded seconds each `storageQuota` takes.
    var quotaDuration: Double = 0
    /// Fast-forwarded seconds each `pollOnce` takes.
    var pollDuration: Double = 0
    /// Fast-forwarded seconds each `signIn` takes.
    var signInDuration: Double = 0
    /// Runs at the end of each `signIn`, before it returns or throws.
    var beforeSignInReturns: (() -> Void)?

    private(set) var signInOtps: [String?] = []
    private(set) var pollStarts: [Double] = []
    private(set) var pollEnds: [Double] = []
    private(set) var maxConcurrentPolls = 0
    private(set) var quotaStarts: [Double] = []
    private(set) var maxConcurrentQuotas = 0
    private var runningQuotas = 0
    private(set) var relayPolicies: [RelayChoice] = []
    private(set) var networkChanges = 0
    private(set) var shutdowns = 0
    private var running = 0

    init(log: CallLog, clock: FakeClock) {
        self.log = log
        self.clock = clock
    }

    @MainActor
    func signIn(otp: String?) async throws -> SignInResult {
        log.record("signIn")
        signInOtps.append(otp)
        if signInDuration > 0 {
            try await clock.sleep(seconds: signInDuration)
        }
        beforeSignInReturns?()
        let result = signInResults.isEmpty ? .success(SignInResult(deviceName: nil, did: nil)) : signInResults.removeFirst()
        return try result.get()
    }

    @MainActor
    func pollOnce() async throws -> PollSummary {
        log.record("pollOnce")
        pollStarts.append(clock.seconds)
        running += 1
        maxConcurrentPolls = max(maxConcurrentPolls, running)
        defer {
            running -= 1
            pollEnds.append(clock.seconds)
        }
        if pollDuration > 0 {
            try await clock.sleep(seconds: pollDuration)
        }
        let result = pollResults.isEmpty ? .success(summary()) : pollResults.removeFirst()
        return try result.get()
    }

    @MainActor
    func reconcileIfDue() async throws -> UInt32? {
        log.record("reconcileIfDue")
        let result = reconcileResults.isEmpty ? .success(nil) : reconcileResults.removeFirst()
        return try result.get()
    }

    @MainActor
    func storageQuota() async throws -> StorageQuota? {
        quotaStarts.append(clock.seconds)
        runningQuotas += 1
        maxConcurrentQuotas = max(maxConcurrentQuotas, runningQuotas)
        defer { runningQuotas -= 1 }
        let result = quotaResults.isEmpty ? .success(quota) : quotaResults.removeFirst()
        if quotaDuration > 0 {
            try await clock.sleep(seconds: quotaDuration)
        }
        return try result.get()
    }

    func setRelayPolicy(_ choice: RelayChoice) {
        log.record("setRelayPolicy")
        relayPolicies.append(choice)
    }

    func networkChanged() {
        log.record("networkChanged")
        networkChanges += 1
    }

    @MainActor
    func shutdown() async {
        log.record("shutdown")
        shutdowns += 1
    }

    func relayTargets() async -> [RelayTarget] {
        relayTargetList
    }
}

struct FakeFailure: Error {}

final class FakeFactory: CoreFactory, @unchecked Sendable {
    private let log: CallLog
    /// Returned in order; the last one is returned again.
    var cores: [FakeCore]
    private(set) var configs: [CoreConfig] = []
    private(set) var secrets: [Secrets?] = []

    init(log: CallLog, cores: [FakeCore]) {
        self.log = log
        self.cores = cores
    }

    func make(config: CoreConfig, secrets: Secrets?) throws -> CoreFacade {
        log.record("make")
        configs.append(config)
        self.secrets.append(secrets)
        return cores.count > 1 ? cores.removeFirst() : cores[0]
    }
}

final class FakeDomains: DomainManaging, @unchecked Sendable {
    /// What `add` records for the app's own domain.
    static let addCall = "add(\(Identifiers.domainID),\(Identifiers.domainDisplayName))"
    private let log: CallLog
    private let clock: FakeClock
    var ids: [String] = []
    var enabled = true
    /// Codes of the next failing `add` calls.
    var addFailures: [Int] = []
    var addAlwaysFails: Int?
    /// A removed domain stays listed until this many recoveries (`add` + `remove`) happened.
    var stuckForRecoveries = 0
    var url = URL(fileURLWithPath: "/Users/tester/Library/CloudStorage/Synonym-Synonym")
    var signalError: Error?
    /// The next this many `isUserEnabled` calls throw.
    var enabledFailures = 0
    var urlFails = false
    /// As the system keeps it: `disconnect` sets it, `reconnect` and `add` clear it.
    private(set) var disconnected = false
    var disconnectError: Error?
    var reconnectError: Error?
    var resolveError: Error?
    /// Fast-forwarded seconds each `disconnect`, `reconnect` and `signalErrorResolved` takes.
    var operationDuration: Double = 0
    /// The most operations of `fileproviderd` (all but the two URL lookups) that ran at one time.
    private(set) var maxConcurrentOperations = 0
    private var runningOperations = 0
    /// The folder of each core id; `itemURL` fails for any other id.
    var itemURLs: [String: URL] = [:]
    private var removes: [String: Int] = [:]

    init(log: CallLog, clock: FakeClock) {
        self.log = log
        self.clock = clock
    }

    @MainActor
    private func operation<T>(_ body: () async throws -> T) async rethrows -> T {
        runningOperations += 1
        maxConcurrentOperations = max(maxConcurrentOperations, runningOperations)
        defer { runningOperations -= 1 }
        return try await body()
    }

    @MainActor
    private func slowOperation(_ failure: Error?) async throws {
        try await operation {
            if operationDuration > 0 {
                try await clock.sleep(seconds: operationDuration)
            }
            if let failure {
                throw failure
            }
        }
    }

    @MainActor
    func disconnect(_ id: String, reason: String) async throws {
        log.record("disconnect(\(id),\(reason))")
        try await slowOperation(disconnectError)
        disconnected = true
    }

    @MainActor
    func reconnect(_ id: String) async throws {
        log.record("reconnect(\(id))")
        try await slowOperation(reconnectError)
        disconnected = false
    }

    @MainActor
    func signalErrorResolved(_ id: String, _ kind: ResolvableError) async throws {
        log.record("signalErrorResolved(\(id),\(kind.rawValue))")
        try await slowOperation(resolveError)
    }

    @MainActor
    func itemURL(_ id: String, itemID: String) async throws -> URL {
        log.record("itemURL(\(id),\(itemID))")
        guard ids.contains(id), let url = itemURLs[itemID] else { throw NSFileProviderError(.noSuchItem) }
        return url
    }

    @MainActor
    func add(_ id: String, displayName: String) async throws {
        log.record("add(\(id),\(displayName))")
        try await operation {
            if let code = addAlwaysFails {
                throw NSError(domain: NSFileProviderErrorDomain, code: code)
            }
            if !addFailures.isEmpty {
                throw NSError(domain: NSFileProviderErrorDomain, code: addFailures.removeFirst())
            }
            if !ids.contains(id) {
                ids.append(id)
            }
            disconnected = false
        }
    }

    @MainActor
    func remove(_ id: String) async throws {
        log.record("remove(\(id))")
        await operation {
            removes[id, default: 0] += 1
            if removes[id, default: 0] > stuckForRecoveries {
                ids.removeAll { $0 == id }
            }
        }
    }

    @MainActor
    func domainIDs() async throws -> [String] {
        log.record("domainIDs")
        return ids
    }

    @MainActor
    func isUserEnabled(_ id: String) async throws -> Bool {
        log.record("isUserEnabled")
        if enabledFailures > 0 {
            enabledFailures -= 1
            throw NSFileProviderError(.providerNotFound)
        }
        return enabled
    }

    @MainActor
    func userVisibleURL(_ id: String) async throws -> URL {
        log.record("userVisibleURL")
        guard ids.contains(id), !urlFails else { throw NSFileProviderError(.noSuchItem) }
        return url
    }

    @MainActor
    func signalWorkingSet(_ id: String) async throws {
        log.record("signalWorkingSet(\(id))")
        if let signalError {
            throw signalError
        }
    }
}

final class FakeProbe: FolderProbe, @unchecked Sendable {
    private let log: CallLog
    private let clock: FakeClock
    /// The first this many `isListable` calls answer false.
    var unlistableChecks = 0
    /// The folder exists while the fast-forwarded time is below this.
    var existsUntil: Double = 0
    private var listChecks = 0

    init(log: CallLog, clock: FakeClock) {
        self.log = log
        self.clock = clock
    }

    func isListable(_ url: URL) -> Bool {
        log.record("isListable")
        listChecks += 1
        return listChecks > unlistableChecks
    }

    func exists(_ url: URL) -> Bool {
        log.record("exists")
        return clock.seconds < existsUntil
    }
}

final class FakeAccounts: AccountStoring, @unchecked Sendable {
    private let log: CallLog?
    var config: AccountConfig?
    var secrets: [String: Secrets] = [:]
    var pendingAttention: PendingAttention?
    var saveConfigError: Error?
    private(set) var savedConfigs: [AccountConfig] = []
    private(set) var savedSecrets: [Secrets] = []

    init(log: CallLog? = nil) {
        self.log = log
    }

    func loadConfig() -> AccountConfig? { config }

    func saveConfig(_ config: AccountConfig) throws {
        log?.record("saveConfig")
        if let saveConfigError {
            throw saveConfigError
        }
        self.config = config
        savedConfigs.append(config)
    }

    func clearConfig() {
        log?.record("clearConfig")
        config = nil
    }

    /// Thrown by the next reads of `loadSecrets`, first one first.
    var loadSecretsErrors: [Error] = []

    func loadSecrets(account: String) throws -> Secrets? {
        if !loadSecretsErrors.isEmpty {
            throw loadSecretsErrors.removeFirst()
        }
        return secrets[account]
    }

    func saveSecrets(_ secrets: Secrets, account: String) throws {
        log?.record("saveSecrets")
        self.secrets[account] = secrets
        savedSecrets.append(secrets)
    }

    func deleteSecrets() throws {
        log?.record("deleteSecrets")
        secrets = [:]
    }

    func updateSecretsAccessibility() throws {
        log?.record("updateSecretsAccessibility")
    }

    func loadPendingAttention() -> PendingAttention? { pendingAttention }

    func savePendingAttention(_ attention: PendingAttention) {
        log?.record("savePendingAttention")
        pendingAttention = attention
    }

    func clearPendingAttention() {
        log?.record("clearPendingAttention")
        pendingAttention = nil
    }
}

final class FakeCleaner: LocalDataCleaning, @unchecked Sendable {
    private let log: CallLog
    var activityDeleteError: Error?

    init(log: CallLog) {
        self.log = log
    }

    func deleteStoreFiles() throws { log.record("deleteStoreFiles") }

    func deleteActivityFile() throws {
        log.record("deleteActivityFile")
        if let activityDeleteError {
            throw activityDeleteError
        }
    }

    func deleteSpikeKeychainItem() throws { log.record("deleteSpikeKeychainItem") }
}

final class FakeLoginItems: LoginItemManaging, @unchecked Sendable {
    private let log: CallLog

    init(log: CallLog) {
        self.log = log
    }

    func register() throws { log.record("loginItem.register") }
    func unregister() throws { log.record("loginItem.unregister") }
}

final class FakeHostLog: HostLogging, @unchecked Sendable {
    private(set) var infos: [String] = []
    private(set) var warnings: [String] = []

    func info(_ message: String) { infos.append(message) }
    func warn(_ message: String) { warnings.append(message) }
}

/// Records `start` and `stop` in the `CallLog`; uses no fast-forwarded time.
final class FakeRelay: RelayHosting, @unchecked Sendable {
    private let log: CallLog
    var startError: Error?
    /// Runs inside `start`, before it returns or throws.
    var duringStart: (() -> Void)?
    private(set) var sources: [RelayTargetSource] = []
    private(set) var stops = 0

    init(log: CallLog) {
        self.log = log
    }

    func start(targets: RelayTargetSource) async throws -> UInt16 {
        log.record("relay.start")
        sources.append(targets)
        duringStart?()
        if let startError {
            throw startError
        }
        return 40000
    }

    func stop() {
        log.record("relay.stop")
        stops += 1
    }
}

/// Totals the test sets; counts how often they are read.
final class FakeTraffic: TrafficCounting, @unchecked Sendable {
    var current = TrafficTotals(up: 0, down: 0)
    private(set) var reads = 0

    var totals: TrafficTotals {
        reads += 1
        return current
    }
}

/// The snapshot the test sets; records the fast-forwarded time of every read.
final class FakeActivity: ActivityReading, @unchecked Sendable {
    private let clock: FakeClock
    var snapshot: ActivitySnapshot?
    private(set) var readTimes: [Double] = []

    init(clock: FakeClock) {
        self.clock = clock
    }

    var reads: Int {
        readTimes.count
    }

    func read() -> ActivitySnapshot? {
        readTimes.append(clock.seconds)
        return snapshot
    }
}

final class FakeRevealer: FolderRevealing, @unchecked Sendable {
    private(set) var revealed: [URL] = []

    func reveal(_ folder: URL) {
        revealed.append(folder)
    }
}

/// Records every `post` and `withdraw` in order.
final class FakeNotifier: UserNotifying, @unchecked Sendable {
    private(set) var steps: [NoticeStep] = []

    func post(_ notice: AttentionNotice) {
        steps.append(.post(notice))
    }

    func withdraw(_ notice: AttentionNotice) {
        steps.append(.withdraw(notice))
    }
}

final class FakeLocalNetwork: LocalNetworkChecking, @unchecked Sendable {
    var denied = false
    private(set) var checks: [String] = []

    func isDenied(host: String, port: UInt16) async -> Bool {
        checks.append("\(host):\(port)")
        return denied
    }
}

final class FakeNetwork: NetworkMonitoring, @unchecked Sendable {
    let updates: AsyncStream<Bool>
    private let continuation: AsyncStream<Bool>.Continuation

    init() {
        (updates, continuation) = AsyncStream<Bool>.makeStream()
    }

    func send(_ satisfied: Bool) {
        continuation.yield(satisfied)
    }
}

final class FakeEvents: SystemEvents, @unchecked Sendable {
    let events: AsyncStream<SystemEvent>
    private let continuation: AsyncStream<SystemEvent>.Continuation

    init() {
        (events, continuation) = AsyncStream<SystemEvent>.makeStream()
    }

    func send(_ event: SystemEvent) {
        continuation.yield(event)
    }
}

/// A `HostController` over fakes, with every call recorded in one `CallLog`.
@MainActor
final class Harness {
    static let sha = String(repeating: "ab", count: 32)
    static let otherSha = String(repeating: "cd", count: 32)

    let clock = FakeClock()
    let log: CallLog
    let core: FakeCore
    let factory: FakeFactory
    let domains: FakeDomains
    let accounts: FakeAccounts
    let probe: FakeProbe
    let network = FakeNetwork()
    let events = FakeEvents()
    let hostLog = FakeHostLog()
    let localNetwork = FakeLocalNetwork()
    let relay: FakeRelay
    let traffic = FakeTraffic()
    let revealer = FakeRevealer()
    let notifier = FakeNotifier()
    let activity: FakeActivity
    let cleaner: FakeCleaner
    /// Replaces `clock` as the controller's `Sleeper`; set it before the first use of `controller`.
    var sleeper: Sleeper?
    let mode: HostMode
    private(set) var states: [HostState] = []
    private var observation: AnyCancellable?

    init(mode: HostMode = .interactive) {
        self.mode = mode
        log = CallLog(clock: clock)
        core = FakeCore(log: log, clock: clock)
        factory = FakeFactory(log: log, cores: [core])
        domains = FakeDomains(log: log, clock: clock)
        activity = FakeActivity(clock: clock)
        cleaner = FakeCleaner(log: log)
        accounts = FakeAccounts(log: log)
        probe = FakeProbe(log: log, clock: clock)
        relay = FakeRelay(log: log)
    }

    var deps: HostDependencies {
        HostDependencies(
            factory: factory,
            domains: domains,
            accounts: accounts,
            cleaner: cleaner,
            sleeper: sleeper ?? clock,
            network: network,
            events: events,
            probe: probe,
            log: hostLog,
            loginItems: FakeLoginItems(log: log),
            storePath: "/tmp/synonym-tests/sync.sqlite",
            localNetwork: localNetwork,
            relay: relay,
            traffic: traffic,
            revealer: revealer,
            notifier: notifier,
            activity: activity
        )
    }

    private var made: HostController?

    var controller: HostController {
        if let made {
            return made
        }
        let controller = HostController(deps: deps, mode: mode)
        observation = controller.$state.sink { [weak self] in self?.states.append($0) }
        made = controller
        return controller
    }

    func another() -> FakeCore {
        FakeCore(log: log, clock: clock)
    }

    /// A stored account whose domain exists, as after an earlier sign-in.
    func storeAccount(target: ConnectTarget = .quickConnect(id: "qc"), relayChoice: RelayChoice = .ask, domain: Bool = true) {
        accounts.config = AccountConfig(target: target, account: "tester", relayChoice: relayChoice)
        accounts.secrets["tester"] = Secrets(password: "pw", deviceName: nil, did: nil)
        if domain {
            domains.ids = [Identifiers.domainID]
        }
    }

    nonisolated static let form = SignInForm(target: .quickConnect("qc"), account: "tester", password: "pw")

    /// Signed in through the UI flow at time 0: the first poll started at 0, then registration.
    func signedIn(form: SignInForm = Harness.form) async {
        await controller.signIn(form)
        await clock.settle()
    }

    /// Runs `body` in its own task, so that time can be advanced while it waits.
    @discardableResult
    func launch(_ body: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        Task { await body() }
    }

    /// Unix milliseconds of the fast-forwarded second `seconds`, as the activity records count.
    func milliseconds(_ seconds: Double) -> Int64 {
        Int64((clock.date(seconds).timeIntervalSince1970 * 1000).rounded())
    }

    var running: HostState? {
        if case .running = controller.state { return controller.state }
        return nil
    }
}
