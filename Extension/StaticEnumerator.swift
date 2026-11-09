import FileProvider
import Shared

/// Enumerates the items returned by `load`. The tree never changes, so there are no changes to report.
final class StaticEnumerator: NSObject, NSFileProviderEnumerator {
    private static let anchor = NSFileProviderSyncAnchor(Data("static".utf8))

    private let load: @Sendable () async throws -> [NSFileProviderItem]
    private var task: Task<Void, Never>?

    init(load: @escaping @Sendable () async throws -> [NSFileProviderItem]) {
        self.load = load
    }

    func invalidate() {
        task?.cancel()
    }

    func enumerateItems(for observer: NSFileProviderEnumerationObserver, startingAt page: NSFileProviderPage) {
        task = Task { [load] in
            do {
                observer.didEnumerate(try await load())
                observer.finishEnumerating(upTo: nil)
            } catch {
                observer.finishEnumeratingWithError(error)
            }
        }
    }

    func enumerateChanges(for observer: NSFileProviderChangeObserver, from anchor: NSFileProviderSyncAnchor) {
        observer.finishEnumeratingChanges(upTo: Self.anchor, moreComing: false)
    }

    func currentSyncAnchor(completionHandler: @escaping (NSFileProviderSyncAnchor?) -> Void) {
        completionHandler(Self.anchor)
    }
}
