import AppKit
import FileProvider
import Foundation
import Network
import ServiceManagement
import Shared
import os

/// The production implementations of the `HostController` protocols.

final class SynCoreFacade: CoreFacade, @unchecked Sendable {
    private let core: SynCore

    init(_ core: SynCore) {
        self.core = core
    }

    func signIn(otp: String?) async throws -> SignInResult { try await core.signIn(otp: otp) }
    func pollOnce() async throws -> PollSummary { try await core.pollOnce() }
    func reconcileIfDue() async throws -> UInt32? { try await core.reconcileIfDue() }
    func storageQuota() async throws -> StorageQuota? { try await core.storageQuota() }
    func setRelayPolicy(_ choice: RelayChoice) { core.setRelayPolicy(choice: choice) }
    func networkChanged() { core.networkChanged() }
    func shutdown() async { await core.shutdown() }
    func relayTargets() async -> [RelayTarget] { await core.relayTargets() }
}

struct SynCoreFactory: CoreFactory {
    func make(config: CoreConfig, secrets: Secrets?) throws -> CoreFacade {
        SynCoreFacade(try SynCore(config: config, secrets: secrets))
    }
}

struct FileProviderDomains: DomainManaging {
    func add(_ id: String, displayName: String) async throws {
        try await NSFileProviderManager.add(NSFileProviderDomain(identifier: NSFileProviderDomainIdentifier(id), displayName: displayName))
    }

    func remove(_ id: String) async throws {
        try await NSFileProviderManager.remove(try await domain(id))
    }

    func domainIDs() async throws -> [String] {
        try await NSFileProviderManager.domains().map(\.identifier.rawValue)
    }

    func isUserEnabled(_ id: String) async throws -> Bool {
        try await domain(id).userEnabled
    }

    func userVisibleURL(_ id: String) async throws -> URL {
        try await manager(id).getUserVisibleURL(for: .rootContainer)
    }

    func signalWorkingSet(_ id: String) async throws {
        try await manager(id).signalEnumerator(for: .workingSet)
    }

    func disconnect(_ id: String, reason: String) async throws {
        try await manager(id).disconnect(reason: reason, options: [.temporary])
    }

    func reconnect(_ id: String) async throws {
        try await manager(id).reconnect()
    }

    func signalErrorResolved(_ id: String, _ kind: ResolvableError) async throws {
        try await manager(id).signalErrorResolved(NSFileProviderError(kind.code))
    }

    func itemURL(_ id: String, itemID: String) async throws -> URL {
        try await manager(id).getUserVisibleURL(for: ItemMapping.identifier(forCoreID: itemID))
    }

    private func domain(_ id: String) async throws -> NSFileProviderDomain {
        guard let domain = try await NSFileProviderManager.domains().first(where: { $0.identifier.rawValue == id }) else {
            throw NSFileProviderError(.providerNotFound)
        }
        return domain
    }

    private func manager(_ id: String) async throws -> NSFileProviderManager {
        guard let manager = NSFileProviderManager(for: try await domain(id)) else {
            throw NSFileProviderError(.providerNotFound)
        }
        return manager
    }
}

private extension ResolvableError {
    var code: NSFileProviderError.Code {
        switch self {
        case .notAuthenticated: .notAuthenticated
        case .serverUnreachable: .serverUnreachable
        case .insufficientQuota: .insufficientQuota
        case .cannotSynchronize: .cannotSynchronize
        }
    }
}

/// `getUserVisibleURL` returns a security-scoped URL (NSFileProviderManager.h): access it only
/// between start and stop.
struct FileFolderProbe: FolderProbe {
    /// The header asks for file coordination when listing the children of the URL.
    func isListable(_ url: URL) -> Bool {
        scoped(url) {
            var listed = false
            var error: NSError?
            NSFileCoordinator().coordinate(readingItemAt: url, options: .immediatelyAvailableMetadataOnly, error: &error) { coordinated in
                listed = (try? FileManager.default.contentsOfDirectory(atPath: coordinated.path)) != nil
            }
            return error == nil && listed
        }
    }

    func exists(_ url: URL) -> Bool {
        scoped(url) { FileManager.default.fileExists(atPath: url.path) }
    }

    private func scoped<T>(_ url: URL, _ body: () -> T) -> T {
        let started = url.startAccessingSecurityScopedResource()
        defer {
            if started { url.stopAccessingSecurityScopedResource() }
        }
        return body()
    }
}

struct SystemSleeper: Sleeper {
    func sleep(seconds: Double) async throws {
        try await Task.sleep(for: .milliseconds(Int(seconds * 1000)))
    }

    var now: Date {
        Date()
    }
}

extension LocalNetworkCheck: LocalNetworkChecking {}

final class PathMonitor: NetworkMonitoring, @unchecked Sendable {
    let updates: AsyncStream<Bool>
    private let monitor = NWPathMonitor()

    init() {
        let (stream, continuation) = AsyncStream<Bool>.makeStream()
        updates = stream
        monitor.pathUpdateHandler = { path in continuation.yield(path.status == .satisfied) }
        monitor.start(queue: DispatchQueue(label: "tech.radiw.synonym.network"))
    }
}

final class WorkspaceEvents: SystemEvents, @unchecked Sendable {
    let events: AsyncStream<SystemEvent>
    private var observers: [NSObjectProtocol] = []

    init() {
        let (stream, continuation) = AsyncStream<SystemEvent>.makeStream()
        events = stream
        observers.append(NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { _ in continuation.yield(.didWake) })
        observers.append(NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in continuation.yield(.didBecomeActive) })
    }
}

struct OSHostLogger: HostLogging {
    private let logger: Logger

    init(category: String = "host") {
        logger = Logger(subsystem: Identifiers.logSubsystem, category: category)
    }

    /// Messages carry only counts, ids of our own domains and error variant names.
    func info(_ message: String) {
        logger.info("\(message, privacy: .public)")
    }

    func warn(_ message: String) {
        logger.warning("\(message, privacy: .public)")
    }
}

struct AppLoginItem: LoginItemManaging {
    func register() throws {
        try SMAppService.mainApp.register()
    }

    func unregister() throws {
        try SMAppService.mainApp.unregister()
    }
}

/// Selects the folder in a Finder window. The folder URL of a domain is security-scoped, as in
/// `FileFolderProbe`.
struct FinderRevealer: FolderRevealing {
    func reveal(_ folder: URL) {
        let started = folder.startAccessingSecurityScopedResource()
        defer {
            if started { folder.stopAccessingSecurityScopedResource() }
        }
        NSWorkspace.shared.activateFileViewerSelecting([folder])
    }
}

struct LocalData: LocalDataCleaning {
    let storeURL: URL
    let activityURL: URL

    func deleteStoreFiles() throws {
        for suffix in ["", "-wal", "-shm"] {
            let url = URL(fileURLWithPath: storeURL.path + suffix)
            if FileManager.default.fileExists(atPath: url.path) {
                try FileManager.default.removeItem(at: url)
            }
        }
    }

    func deleteActivityFile() throws {
        if FileManager.default.fileExists(atPath: activityURL.path) {
            try FileManager.default.removeItem(at: activityURL)
        }
    }

    func deleteSpikeKeychainItem() throws {
        try SystemKeychain(accessGroup: Identifiers.keychainAccessGroup).delete(service: Identifiers.spikeKeychainService)
    }
}

/// Stands in when the App Group container is missing; every account read finds nothing.
struct UnavailableAccounts: AccountStoring {
    struct Unavailable: Error {}

    func loadConfig() -> AccountConfig? { nil }
    func saveConfig(_ config: AccountConfig) throws { throw Unavailable() }
    func clearConfig() {}
    func loadSecrets(account: String) throws -> Secrets? { nil }
    func saveSecrets(_ secrets: Secrets, account: String) throws { throw Unavailable() }
    func deleteSecrets() throws {}
    func updateSecretsAccessibility() throws {}
    func loadPendingAttention() -> PendingAttention? { nil }
    func savePendingAttention(_ attention: PendingAttention) {}
    func clearPendingAttention() {}
}

extension HostDependencies {
    /// `relayLog` receives the relay's lines; default: os_log category `relay`. The menu-bar app
    /// passes the `notifier` whose clicks it handles.
    static func system(
        relayLog: HostLogging = OSHostLogger(category: "relay"),
        notifier: UserNotifying = SystemNotifier(center: SystemNotificationCenter(), log: OSHostLogger())
    ) -> HostDependencies {
        let container = Identifiers.groupContainer() ?? FileManager.default.temporaryDirectory
        let store = Identifiers.storeURL(in: container)
        let activity = Identifiers.activityURL(in: container)
        let relay = RelayServer(file: Identifiers.relayURL(in: container), random: SystemRandom(), log: relayLog)
        return HostDependencies(
            factory: SynCoreFactory(),
            domains: FileProviderDomains(),
            accounts: AccountStore.shared() ?? UnavailableAccounts(),
            cleaner: LocalData(storeURL: store, activityURL: activity),
            sleeper: SystemSleeper(),
            network: PathMonitor(),
            events: WorkspaceEvents(),
            probe: FileFolderProbe(),
            log: OSHostLogger(),
            loginItems: AppLoginItem(),
            storePath: store.path,
            localNetwork: LocalNetworkCheck(),
            relay: relay,
            traffic: relay,
            revealer: FinderRevealer(),
            notifier: notifier,
            activity: ActivityFile(url: activity)
        )
    }
}
