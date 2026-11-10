import FileProvider
import UniformTypeIdentifiers

/// Type conversions between `SynCore` values and File Provider values. No business rules.
public enum ItemMapping {
    public static func identifier(forCoreID id: String) -> NSFileProviderItemIdentifier {
        id == Identifiers.rootContainer ? .rootContainer : NSFileProviderItemIdentifier(id)
    }

    /// The trash is not supported: deletes go to the NAS recycle bin.
    public static func coreID(for identifier: NSFileProviderItemIdentifier) throws -> String {
        switch identifier {
        case .rootContainer: Identifiers.rootContainer
        case .trashContainer, .workingSet: throw NSFileProviderError(.noSuchItem)
        default: identifier.rawValue
        }
    }

    /// The initial pages carry no offset; the order is fixed by `SynCore`.
    public static func corePage(_ page: NSFileProviderPage) -> Data? {
        let initial = [NSFileProviderPage.initialPageSortedByName as Data, NSFileProviderPage.initialPageSortedByDate as Data]
        return initial.contains(page.rawValue) ? nil : page.rawValue
    }

    public static func contentType(for item: FpItem) -> UTType {
        if item.isFolder {
            return .folder
        }
        let ext = (item.name as NSString).pathExtension
        return UTType(filenameExtension: ext) ?? .data
    }

    public static func modificationDate(for item: FpItem) -> Date {
        Date(timeIntervalSince1970: TimeInterval(item.modifiedTime))
    }

    public static func itemVersion(for item: FpItem) -> NSFileProviderItemVersion {
        NSFileProviderItemVersion(contentVersion: item.contentVersion, metadataVersion: item.metadataVersion)
    }

    public static func capabilities(for item: FpItem) -> NSFileProviderItemCapabilities {
        let c = item.capabilities
        var result: NSFileProviderItemCapabilities = []
        if c.read {
            result.insert(.allowsReading)
            if item.isFolder {
                result.insert(.allowsContentEnumerating)
            }
        }
        if c.write { result.insert(.allowsWriting) }
        if c.rename { result.insert(.allowsRenaming) }
        if c.reparent { result.insert(.allowsReparenting) }
        if c.delete { result.insert(.allowsDeleting) }
        if c.addSubItems { result.insert(.allowsAddingSubItems) }
        return result
    }

    /// Which of the fields `SynCore` acts on changed; other fields (tags, dates) change nothing.
    public static func modification(
        of item: NSFileProviderItem,
        changedFields: NSFileProviderItemFields,
        contents: URL?
    ) throws -> FpModify {
        FpModify(
            newParent: changedFields.contains(.parentItemIdentifier) ? try coreID(for: item.parentItemIdentifier) : nil,
            newName: changedFields.contains(.filename) ? item.filename : nil,
            content: changedFields.contains(.contents) && contents != nil
        )
    }

    /// Unix seconds of the item's modification date, or of `fallback` when it has none.
    public static func unixTime(of item: NSFileProviderItem, fallback: Date) -> Int64 {
        let date = (item.contentModificationDate ?? nil) ?? fallback
        return Int64(date.timeIntervalSince1970)
    }
}
