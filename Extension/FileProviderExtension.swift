import FileProvider
import Shared
import os

/// Each method converts types and calls one `SynCore` method; every decision is in Rust.
final class FileProviderExtension: NSObject, NSFileProviderReplicatedExtension {
    private static let log = ExtensionDiagnostics.log

    private let domain: NSFileProviderDomain
    private let accounts: AccountStoring?
    /// nil without an `AccountConfig`: only the root item is available.
    private let core: SynCore?

    /// One per process: it is the only writer of `activity.json` (spec 2611.0010).
    private static let recorder: ActivityRecorder? = Identifiers.groupContainer().map { container in
        ActivityRecorder(
            store: ActivityFile(url: Identifiers.activityURL(in: container)),
            timing: SystemActivityTiming(),
            classify: { IssueVerdict.provisional($0) },
            log: { message in log.notice("\(message, privacy: .public)") }
        )
    }

    required init(domain: NSFileProviderDomain) {
        self.domain = domain
        accounts = AccountStore.shared()
        core = Self.makeCore(accounts)
        super.init()
        if core != nil {
            _ = Self.recorder
        }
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
            log.error("cannot open SynCore: \(ExtensionDiagnostics.variant(error), privacy: .public) \(String(describing: error), privacy: .private)")
            return nil
        }
    }

    func invalidate() {
        guard let core else { return }
        Task { await core.shutdown() }
    }

    private func report(_ error: Error) -> NSError {
        ExtensionDiagnostics.report(error, accounts: accounts, core: core)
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

    /// `perform`, with the operation recorded in `activity.json`. `activity` is nil for an
    /// operation that the recorder ignores, or that fails before it reaches `SynCore`;
    /// `operation` returns the id of the resulting item.
    private func perform(
        recording activity: @escaping @Sendable (SynCore) async -> ActivityOperation?,
        _ operation: @escaping @Sendable (SynCore, CancelToken, ProgressSink) async throws -> String?,
        failure: @escaping @Sendable (Error) -> Void
    ) -> Progress {
        perform({ core, token, progress in
            let bridge = ProgressBridge(progress)
            guard let recorder = Self.recorder, let activity = await activity(core) else {
                _ = try await operation(core, token, bridge)
                return
            }
            let ticket = recorder.begin(activity)
            do {
                recorder.succeed(ticket, itemID: try await operation(core, token, ticket.sink(over: bridge)))
            } catch {
                recorder.fail(ticket, error)
                throw error
            }
        }, failure: failure)
    }

    private static func lookup(in core: SynCore) -> ActivityOperation.Lookup {
        { id in
            let item = try await core.item(id: id)
            return (item.parentId, item.name)
        }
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
        return perform(recording: { core in
            guard let id = try? ItemMapping.coreID(for: itemIdentifier) else { return nil }
            return await .download(id: id, lookup: Self.lookup(in: core))
        }, { core, token, progress in
            guard let manager = NSFileProviderManager(for: domain) else {
                throw NSFileProviderError(.providerNotFound)
            }
            let fetched = try await core.fetchContents(
                id: try ItemMapping.coreID(for: itemIdentifier),
                destDir: try manager.temporaryDirectoryURL().path,
                progress: progress,
                cancel: token
            )
            completionHandler(URL(fileURLWithPath: fetched.path), FileProviderItem(fetched.item), nil)
            return nil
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
        perform(recording: { _ in
            guard let parent = try? ItemMapping.coreID(for: itemTemplate.parentItemIdentifier) else { return nil }
            return .create(parentID: parent, name: itemTemplate.filename, hasContent: url != nil)
        }, { core, token, progress in
            let item = try await core.createItem(
                parent: try ItemMapping.coreID(for: itemTemplate.parentItemIdentifier),
                name: itemTemplate.filename,
                isFolder: itemTemplate.contentType?.conforms(to: .folder) ?? false,
                contentPath: url?.path,
                modifiedTime: ItemMapping.unixTime(of: itemTemplate, fallback: Date()),
                progress: progress,
                cancel: token
            )
            completionHandler(FileProviderItem(item), [], false, nil)
            return item.id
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
        perform(recording: { _ in
            guard let id = try? ItemMapping.coreID(for: item.itemIdentifier),
                  let changes = try? ItemMapping.modification(of: item, changedFields: changedFields, contents: newContents)
            else {
                return nil
            }
            let parent = (try? ItemMapping.coreID(for: item.parentItemIdentifier)) ?? ""
            return .modify(id: id, parentID: parent, name: item.filename, changes: changes)
        }, { core, token, progress in
            let modified = try await core.modifyItem(
                id: try ItemMapping.coreID(for: item.itemIdentifier),
                changes: try ItemMapping.modification(of: item, changedFields: changedFields, contents: newContents),
                contentPath: newContents?.path,
                modifiedTime: ItemMapping.unixTime(of: item, fallback: Date()),
                progress: progress,
                cancel: token
            )
            completionHandler(FileProviderItem(modified), [], false, nil)
            return nil
        }, failure: { [self] error in completionHandler(nil, [], false, report(error)) })
    }

    func deleteItem(
        identifier: NSFileProviderItemIdentifier,
        baseVersion version: NSFileProviderItemVersion,
        options: NSFileProviderDeleteItemOptions = [],
        request: NSFileProviderRequest,
        completionHandler: @escaping (Error?) -> Void
    ) -> Progress {
        perform(recording: { core in
            guard let id = try? ItemMapping.coreID(for: identifier) else { return nil }
            return await .delete(id: id, lookup: Self.lookup(in: core))
        }, { core, token, _ in
            try await core.deleteItem(id: try ItemMapping.coreID(for: identifier), cancel: token)
            completionHandler(nil)
            return nil
        }, failure: { [self] error in completionHandler(report(error)) })
    }

    func enumerator(for containerItemIdentifier: NSFileProviderItemIdentifier, request: NSFileProviderRequest) throws -> NSFileProviderEnumerator {
        let core = try requireCore()
        let accounts = accounts
        let report: @Sendable (Error) -> Error = { ExtensionDiagnostics.report($0, accounts: accounts, core: core) }
        if containerItemIdentifier == .workingSet {
            return WorkingSetEnumerator(core: core, report: report)
        }
        return FolderEnumerator(core: core, folder: try ItemMapping.coreID(for: containerItemIdentifier), report: report)
    }
}
