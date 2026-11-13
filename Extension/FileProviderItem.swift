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

extension FileProviderItem: NSFileProviderItemDecorating {
    var decorations: [NSFileProviderItemDecorationIdentifier]? {
        ItemDecoration.identifiers(for: item)
    }
}

/// Which Finder decorations an `FpItem` gets. The identifiers are the ones the extension's
/// Info.plist declares in `NSFileProviderDecorations` (`project.yml`).
enum ItemDecoration {
    static let readOnly = NSFileProviderItemDecorationIdentifier("tech.radiw.synonym.fileprovider.read-only")

    static func identifiers(for item: FpItem) -> [NSFileProviderItemDecorationIdentifier] {
        isReadOnly(item) ? [readOnly] : []
    }

    /// The account cannot change a file's content, or cannot put items in a folder. The domain
    /// root is never writable for a structural reason, not because of the account.
    static func isReadOnly(_ item: FpItem) -> Bool {
        guard item.id != Identifiers.rootContainer else { return false }
        return item.isFolder ? !item.capabilities.addSubItems : !item.capabilities.write
    }
}
