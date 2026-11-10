import FileProvider
import Shared

/// Every stored item; its changes are the store journal that the HostApp's polling writes.
final class WorkingSetEnumerator: CoreEnumerator, NSFileProviderEnumerator {
    func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        do {
            finish(observer, with: try core.enumerateWorkingSet(page: ItemMapping.corePage(page)))
        } catch {
            observer.finishEnumeratingWithError(report(error))
        }
    }
}
