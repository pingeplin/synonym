import FileProvider
import Shared
import UniformTypeIdentifiers

final class FileProviderItem: NSObject, NSFileProviderItem {
    private static let version = NSFileProviderItemVersion(contentVersion: Data("1".utf8), metadataVersion: Data("1".utf8))

    private let item: StaticItem
    private let size: Int?

    /// `size` is nil for folders.
    init(_ item: StaticItem, size: Int?) {
        self.item = item
        self.size = size
    }

    /// Declares the real size of every file, diagnostic files included: a placeholder
    /// declared with a nil size is read back as 0 bytes even after `fetchContents`.
    static func make(_ item: StaticItem, contents: ContentSource) async throws -> FileProviderItem {
        switch item.kind {
        case .folder: FileProviderItem(item, size: nil)
        case .file(let content): FileProviderItem(item, size: try await contents.data(for: content).count)
        }
    }

    var itemIdentifier: NSFileProviderItemIdentifier {
        NSFileProviderItemIdentifier(item.id)
    }

    var parentItemIdentifier: NSFileProviderItemIdentifier {
        NSFileProviderItemIdentifier(item.parentID)
    }

    var filename: String {
        item.name
    }

    var contentType: UTType {
        switch item.kind {
        case .folder: .folder
        case .file: .plainText
        }
    }

    var capabilities: NSFileProviderItemCapabilities {
        switch item.kind {
        case .folder: [.allowsReading, .allowsContentEnumerating]
        case .file: .allowsReading
        }
    }

    var documentSize: NSNumber? {
        size.map { NSNumber(value: $0) }
    }

    var itemVersion: NSFileProviderItemVersion {
        Self.version
    }
}
