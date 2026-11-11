import FileProvider
import Shared
import os

/// Each method converts types and calls one `SynCore` method; every decision is in Rust.
final class FileProviderExtension: NSObject, NSFileProviderReplicatedExtension {
    private static let log = Logger(subsystem: Identifiers.logSubsystem, category: "extension")

    private let domain: NSFileProviderDomain
    private let accounts: AccountStoring?
    /// nil without an `AccountConfig`: only the root item is available.
    private let core: SynCore?

    required init(domain: NSFileProviderDomain) {
        self.domain = domain
        accounts = AccountStore.shared()
        core = Self.makeCore(accounts)
        super.init()
    }

    private static func makeCore(_ accounts: AccountStoring?) -> SynCore? {
        guard let accounts, let config = accounts.loadConfig(), let container = Identifiers.groupContainer() else {
            return nil
        }
        let secrets = try? accounts.loadSecrets(account: config.account)
        let storePath = Identifiers.storeURL(in: container).path
        let relayFile = Identifiers.relayURL(in: container).path
        do {
            return try SynCore(config: config.coreConfig(storePath: storePath, relayFile: relayFile), secrets: secrets)
        } catch {
            log.error("cannot open SynCore: \(Self.variant(error), privacy: .public) \(String(describing: error), privacy: .private)")
            return nil
        }
    }

    func invalidate() {
        guard let core else { return }
        Task { await core.shutdown() }
    }

    private func report(_ error: Error) -> NSError {
        Self.report(error, accounts: accounts, core: core)
    }

    /// Logs the variant, and for an unreachable direct target either that it went through the
    /// HostApp's relay or whether macOS denies this process the local network; then maps the
    /// error. Details stay private.
    private static func report(_ error: Error, accounts: AccountStoring?, core: SynCore?) -> NSError {
        log.info("operation failed: \(variant(error), privacy: .public) \(String(describing: error), privacy: .private)")
        let target = accounts?.loadConfig()?.target
        if case .ServerUnreachable(let detail) = error as? CoreError, case .direct = target {
            log.info("unreachable direct target: kind=\(kind(of: detail), privacy: .public)")
        }
        switch UnreachableDiagnosis.plan(for: error, target: target, usesRelay: core?.usesRelay() ?? false) {
        case .viaRelay:
            log.info("unreachable direct target: via relay")
        case .checkLocalNetwork(let host, let port):
            Task {
                let denied = await LocalNetworkCheck().isDenied(host: host, port: port)
                log.info("unreachable direct target: localNetworkDenied=\(denied, privacy: .public)")
            }
        case .none:
            break
        }
        return ErrorMapping.report(error, to: accounts)
    }

    /// The leading words of an error detail, letters and spaces only, so no address can appear.
    private static func kind(of detail: String) -> String {
        let words = detail.prefix { $0.isLetter || $0 == " " || $0 == ":" }
        return String(words.filter { $0.isLetter || $0 == " " || $0 == ":" }.prefix(80))
    }

    /// The `CoreError` variant, or the error domain and code; never a message.
    private static func variant(_ error: Error) -> String {
        if let core = error as? CoreError {
            return core.variantName
        }
        let ns = error as NSError
        return "\(ns.domain) \(ns.code)"
    }

    /// Whether Finder or the system asked for a download. The requesting program's name is not
    /// available: `requestingExecutable` is nil unless the app is installed by an MDM profile.
    private static func requester(of request: NSFileProviderRequest) -> String {
        "fileViewer=\(request.isFileViewerRequest) system=\(request.isSystemRequest)"
    }

    private func requireCore() throws -> SynCore {
        guard let core else { throw NSFileProviderError(.notAuthenticated) }
        return core
    }

    /// Runs `operation` with a cancel token wired to the returned `Progress`.
    private func perform(_ operation: @escaping @Sendable (SynCore, CancelToken, Progress) async throws -> Void, failure: @escaping @Sendable (Error) -> Void) -> Progress {
        let token = CancelToken()
        let progress = Progress.cancelling(token)
        let core = self.core
        Task {
            do {
                guard let core else { throw NSFileProviderError(.notAuthenticated) }
                try await operation(core, token, progress)
            } catch {
                failure(error)
            }
        }
        return progress
    }

    func item(
        for identifier: NSFileProviderItemIdentifier,
        request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, Error?) -> Void
    ) -> Progress {
        if identifier == .rootContainer, core == nil {
            completionHandler(FileProviderItem(rootItem()), nil)
            return Progress()
        }
        return perform({ core, _, _ in
            let item = try await core.item(id: try ItemMapping.coreID(for: identifier))
            completionHandler(FileProviderItem(item), nil)
        }, failure: { [self] error in completionHandler(nil, report(error)) })
    }

    func fetchContents(
        for itemIdentifier: NSFileProviderItemIdentifier,
        version requestedVersion: NSFileProviderItemVersion?,
        request: NSFileProviderRequest,
        completionHandler: @escaping (URL?, NSFileProviderItem?, Error?) -> Void
    ) -> Progress {
        let domain = domain
        Self.log.notice("download requested: \(Self.requester(of: request), privacy: .public)")
        return perform({ core, token, progress in
            guard let manager = NSFileProviderManager(for: domain) else {
                throw NSFileProviderError(.providerNotFound)
            }
            let fetched = try await core.fetchContents(
                id: try ItemMapping.coreID(for: itemIdentifier),
                destDir: try manager.temporaryDirectoryURL().path,
                progress: ProgressBridge(progress),
                cancel: token
            )
            completionHandler(URL(fileURLWithPath: fetched.path), FileProviderItem(fetched.item), nil)
        }, failure: { [self] error in completionHandler(nil, nil, report(error)) })
    }

    func createItem(
        basedOn itemTemplate: NSFileProviderItem,
        fields: NSFileProviderItemFields,
        contents url: URL?,
        options: NSFileProviderCreateItemOptions = [],
        request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void
    ) -> Progress {
        perform({ core, token, progress in
            let item = try await core.createItem(
                parent: try ItemMapping.coreID(for: itemTemplate.parentItemIdentifier),
                name: itemTemplate.filename,
                isFolder: itemTemplate.contentType?.conforms(to: .folder) ?? false,
                contentPath: url?.path,
                modifiedTime: ItemMapping.unixTime(of: itemTemplate, fallback: Date()),
                progress: ProgressBridge(progress),
                cancel: token
            )
            completionHandler(FileProviderItem(item), [], false, nil)
        }, failure: { [self] error in completionHandler(nil, [], false, report(error)) })
    }

    func modifyItem(
        _ item: NSFileProviderItem,
        baseVersion version: NSFileProviderItemVersion,
        changedFields: NSFileProviderItemFields,
        contents newContents: URL?,
        options: NSFileProviderModifyItemOptions = [],
        request: NSFileProviderRequest,
        completionHandler: @escaping (NSFileProviderItem?, NSFileProviderItemFields, Bool, Error?) -> Void
    ) -> Progress {
        perform({ core, token, progress in
            let modified = try await core.modifyItem(
                id: try ItemMapping.coreID(for: item.itemIdentifier),
                changes: try ItemMapping.modification(of: item, changedFields: changedFields, contents: newContents),
                contentPath: newContents?.path,
                modifiedTime: ItemMapping.unixTime(of: item, fallback: Date()),
                progress: ProgressBridge(progress),
                cancel: token
            )
            completionHandler(FileProviderItem(modified), [], false, nil)
        }, failure: { [self] error in completionHandler(nil, [], false, report(error)) })
    }

    func deleteItem(
        identifier: NSFileProviderItemIdentifier,
        baseVersion version: NSFileProviderItemVersion,
        options: NSFileProviderDeleteItemOptions = [],
        request: NSFileProviderRequest,
        completionHandler: @escaping (Error?) -> Void
    ) -> Progress {
        perform({ core, token, _ in
            try await core.deleteItem(id: try ItemMapping.coreID(for: identifier), cancel: token)
            completionHandler(nil)
        }, failure: { [self] error in completionHandler(report(error)) })
    }

    func enumerator(for containerItemIdentifier: NSFileProviderItemIdentifier, request: NSFileProviderRequest) throws -> NSFileProviderEnumerator {
        let core = try requireCore()
        let accounts = accounts
        let report: @Sendable (Error) -> Error = { Self.report($0, accounts: accounts, core: core) }
        if containerItemIdentifier == .workingSet {
            return WorkingSetEnumerator(core: core, report: report)
        }
        return FolderEnumerator(core: core, folder: try ItemMapping.coreID(for: containerItemIdentifier), report: report)
    }
}
