import FileProvider
import Shared

/// The part both enumerators share: changes come from the store journal. Each subclass adds
/// `enumerateItems` and the `NSFileProviderEnumerator` conformance.
class CoreEnumerator: NSObject {
    let core: SynCore
    let report: @Sendable (Error) -> Error

    init(core: SynCore, report: @escaping @Sendable (Error) -> Error) {
        self.core = core
        self.report = report
    }

    @objc func invalidate() {}

    @objc(enumerateChangesForObserver:fromSyncAnchor:) func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        do {
            let changes = try core.changesSince(anchor: anchor.rawValue)
            observer.didUpdate(changes.updated.map(FileProviderItem.init))
            observer.didDeleteItems(withIdentifiers: changes.deleted.map(ItemMapping.identifier(forCoreID:)))
            observer.finishEnumeratingChanges(upTo: NSFileProviderSyncAnchor(changes.nextAnchor), moreComing: false)
        } catch {
            observer.finishEnumeratingWithError(report(error))
        }
    }

    @objc(currentSyncAnchorWithCompletionHandler:) func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        completionHandler((try? core.currentAnchor()).map { NSFileProviderSyncAnchor($0) })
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
        Task {
            do {
                let result = try await core.enumerate(folder: folder, page: ItemMapping.corePage(page))
                self.finish(observer, with: result)
            } catch {
                observer.finishEnumeratingWithError(report(error))
            }
        }
    }
}
