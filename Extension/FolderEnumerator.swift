import FileProvider
import Shared
import os

/// The part both enumerators share: changes come from the store journal. Each subclass adds
/// `enumerateItems` and the `NSFileProviderEnumerator` conformance.
class CoreEnumerator: NSObject {
    fileprivate static let log = Logger(subsystem: Identifiers.logSubsystem, category: "extension")

    let core: SynCore
    let report: @Sendable (Error) -> Error

    init(core: SynCore, report: @escaping @Sendable (Error) -> Error) {
        self.core = core
        self.report = report
    }

    @objc func invalidate() {}

    @objc(enumerateChangesForObserver:fromSyncAnchor:) func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        do {
            let batch = try ChangeFeed.changes(in: core, since: anchor)
            observer.didUpdate(batch.changes.updated.map(FileProviderItem.init))
            observer.didDeleteItems(withIdentifiers: batch.changes.deleted.map(ItemMapping.identifier(forCoreID:)))
            observer.finishEnumeratingChanges(upTo: batch.next, moreComing: false)
        } catch let error as NSFileProviderError where error.code == .syncAnchorExpired {
            Self.log.notice("sync anchor refused (mapping epoch or length): the system lists every item again")
            observer.finishEnumeratingWithError(error)
        } catch {
            observer.finishEnumeratingWithError(report(error))
        }
    }

    @objc(currentSyncAnchorWithCompletionHandler:) func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        completionHandler(ChangeFeed.currentAnchor(of: core))
    }

    func finish(_ observer: NSFileProviderEnumerationObserver, with page: FpPage) {
        observer.didEnumerate(page.items.map(FileProviderItem.init))
        observer.finishEnumerating(upTo: page.nextPage.map { NSFileProviderPage($0) })
    }
}

/// One folder's children: from the store, or the first time from the NAS.
final class FolderEnumerator: CoreEnumerator, NSFileProviderEnumerator {
    private let folder: String

    init(core: SynCore, folder: String, report: @escaping @Sendable (Error) -> Error) {
        self.folder = folder
        super.init(core: core, report: report)
    }

    func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        let core = core, folder = folder, report = report
        let corePage = ItemMapping.corePage(page)
        Task {
            do {
                let started = ContinuousClock.now
                let result = try await core.enumerate(folder: folder, page: corePage)
                if corePage == nil {
                    let milliseconds = Int((ContinuousClock.now - started) / .milliseconds(1))
                    Self.log.notice("core.enumerate first page: \(milliseconds, privacy: .public) ms, \(result.items.count, privacy: .public) items")
                }
                self.finish(observer, with: result)
            } catch {
                observer.finishEnumeratingWithError(report(error))
            }
        }
    }
}
