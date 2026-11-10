import FileProvider
import Shared
import UniformTypeIdentifiers

/// An `FpItem` as File Provider sees it.
final class FileProviderItem: NSObject, NSFileProviderItem {
    let item: FpItem

    init(_ item: FpItem) {
        self.item = item
    }

    var itemIdentifier: NSFileProviderItemIdentifier {
        ItemMapping.identifier(forCoreID: item.id)
    }

    var parentItemIdentifier: NSFileProviderItemIdentifier {
        ItemMapping.identifier(forCoreID: item.parentId)
    }

    var filename: String {
        item.name
    }

    var contentType: UTType {
        ItemMapping.contentType(for: item)
    }

    var capabilities: NSFileProviderItemCapabilities {
        ItemMapping.capabilities(for: item)
    }

    /// The real size: a placeholder declared without one reads back as 0 bytes.
    var documentSize: NSNumber? {
        NSNumber(value: item.size)
    }

    var contentModificationDate: Date? {
        ItemMapping.modificationDate(for: item)
    }

    var itemVersion: NSFileProviderItemVersion {
        ItemMapping.itemVersion(for: item)
    }
}
