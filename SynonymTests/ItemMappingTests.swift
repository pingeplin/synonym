import FileProvider
import Shared
import UniformTypeIdentifiers
import XCTest

func makeItem(
    id: String = "123",
    parentId: String = "456",
    name: String = "report.pdf",
    isFolder: Bool = false,
    size: UInt64 = 0,
    modifiedTime: Int64 = 0,
    capabilities: FpCapabilities = FpCapabilities(read: false, write: false, rename: false, reparent: false, delete: false, addSubItems: false)
) -> FpItem {
    FpItem(
        id: id,
        parentId: parentId,
        name: name,
        isFolder: isFolder,
        size: size,
        modifiedTime: modifiedTime,
        contentVersion: Data("hash:abc".utf8),
        metadataVersion: Data([0, 1, 2, 3, 4, 5, 6, 7]),
        capabilities: capabilities
    )
}

final class ItemMappingTests: XCTestCase {
    func testX1RootAndPlainIdentifiersMapBothWays() throws {
        XCTAssertEqual(ItemMapping.identifier(forCoreID: "__root__"), .rootContainer)
        XCTAssertEqual(ItemMapping.identifier(forCoreID: "123"), NSFileProviderItemIdentifier("123"))
        XCTAssertEqual(try ItemMapping.coreID(for: .rootContainer), "__root__")
        XCTAssertEqual(try ItemMapping.coreID(for: NSFileProviderItemIdentifier("123")), "123")
    }

    func testX1RootItemParentIsTheRootContainer() {
        let root = FileProviderItem(rootItem())

        XCTAssertEqual(root.itemIdentifier, .rootContainer)
        XCTAssertEqual(root.parentItemIdentifier, .rootContainer)
    }

    func testX1TrashContainerIsNoSuchItem() {
        XCTAssertThrowsError(try ItemMapping.coreID(for: .trashContainer)) { error in
            XCTAssertEqual((error as? NSFileProviderError)?.code, .noSuchItem)
        }
    }

    func testX1InitialPagesBecomeNilAndOtherPagesPassThrough() {
        let page = Data([0, 0, 0, 0, 0, 0, 0, 2])

        XCTAssertNil(ItemMapping.corePage(NSFileProviderPage(NSFileProviderPage.initialPageSortedByName as Data)))
        XCTAssertNil(ItemMapping.corePage(NSFileProviderPage(NSFileProviderPage.initialPageSortedByDate as Data)))
        XCTAssertEqual(ItemMapping.corePage(NSFileProviderPage(page)), page)
    }

    func testX2RootItemHasTheFilenameSynonym() {
        let root = FileProviderItem(rootItem())

        XCTAssertEqual(root.filename, "Synonym")
        XCTAssertFalse(root.filename.isEmpty)
    }

    func testX3SizeAndDateAreDeclared() {
        let item = FileProviderItem(makeItem(size: 5_242_880, modifiedTime: 1_700_000_000))

        XCTAssertEqual(item.documentSize?.uint64Value, 5_242_880)
        XCTAssertEqual(item.contentModificationDate?.timeIntervalSince1970, 1_700_000_000)
    }

    func testX4ItemVersionCarriesBothVersions() {
        let fp = makeItem()

        let version = FileProviderItem(fp).itemVersion

        XCTAssertEqual(version.contentVersion, fp.contentVersion)
        XCTAssertEqual(version.metadataVersion, fp.metadataVersion)
    }

    func testX5EachFlagAddsOnlyItsCapability() {
        let none = FpCapabilities(read: false, write: false, rename: false, reparent: false, delete: false, addSubItems: false)
        let cases: [(FpCapabilities, NSFileProviderItemCapabilities)] = [
            (FpCapabilities(read: true, write: false, rename: false, reparent: false, delete: false, addSubItems: false), [.allowsReading, .allowsEvicting]),
            (FpCapabilities(read: false, write: true, rename: false, reparent: false, delete: false, addSubItems: false), .allowsWriting),
            (FpCapabilities(read: false, write: false, rename: true, reparent: false, delete: false, addSubItems: false), .allowsRenaming),
            (FpCapabilities(read: false, write: false, rename: false, reparent: true, delete: false, addSubItems: false), .allowsReparenting),
            (FpCapabilities(read: false, write: false, rename: false, reparent: false, delete: true, addSubItems: false), .allowsDeleting),
            (FpCapabilities(read: false, write: false, rename: false, reparent: false, delete: false, addSubItems: true), .allowsAddingSubItems),
        ]

        XCTAssertEqual(FileProviderItem(makeItem(capabilities: none)).capabilities, [])
        for (flags, expected) in cases {
            XCTAssertEqual(FileProviderItem(makeItem(capabilities: flags)).capabilities, expected, "\(flags)")
        }
    }

    func testX5FoldersAreEnumerableAndNothingIsTrashable() {
        let all = FpCapabilities(read: true, write: true, rename: true, reparent: true, delete: true, addSubItems: true)

        let none = FpCapabilities(read: false, write: false, rename: false, reparent: false, delete: false, addSubItems: false)

        let folder = FileProviderItem(makeItem(isFolder: true, capabilities: all)).capabilities
        let file = FileProviderItem(makeItem(isFolder: false, capabilities: all)).capabilities
        let unreadable = FileProviderItem(makeItem(isFolder: true, capabilities: none)).capabilities

        XCTAssertTrue(folder.contains(.allowsContentEnumerating))
        XCTAssertFalse(unreadable.contains(.allowsContentEnumerating))
        XCTAssertFalse(folder.contains(.allowsTrashing))
        XCTAssertFalse(file.contains(.allowsTrashing))
    }

    func testX5ReadableItemsCanBeEvicted() {
        let readOnly = FpCapabilities(read: true, write: false, rename: false, reparent: false, delete: false, addSubItems: false)
        let writeOnly = FpCapabilities(read: false, write: true, rename: true, reparent: true, delete: true, addSubItems: true)

        XCTAssertTrue(FileProviderItem(makeItem(isFolder: false, capabilities: readOnly)).capabilities.contains(.allowsEvicting))
        XCTAssertTrue(FileProviderItem(makeItem(isFolder: true, capabilities: readOnly)).capabilities.contains(.allowsEvicting))
        XCTAssertFalse(FileProviderItem(makeItem(isFolder: false, capabilities: writeOnly)).capabilities.contains(.allowsEvicting))
    }

    func testX9SyncAnchorCarriesTheCoreAnchorAndTheMappingEpoch() {
        let core = Data((0..<16).map { UInt8($0) })

        let anchor = ItemMapping.syncAnchor(forCoreAnchor: core)

        XCTAssertEqual(anchor.rawValue, core + [ItemMapping.mappingEpoch])
        XCTAssertEqual(ItemMapping.coreAnchor(from: anchor), core)
    }

    func testX9AnchorFromAnotherEpochIsRefused() {
        let core = Data(repeating: 7, count: 16)
        let withoutEpoch = NSFileProviderSyncAnchor(core)
        let otherEpoch = NSFileProviderSyncAnchor(core + [ItemMapping.mappingEpoch &+ 1])
        let tooLong = NSFileProviderSyncAnchor(core + [ItemMapping.mappingEpoch, ItemMapping.mappingEpoch])

        XCTAssertNil(ItemMapping.coreAnchor(from: withoutEpoch))
        XCTAssertNil(ItemMapping.coreAnchor(from: otherEpoch))
        XCTAssertNil(ItemMapping.coreAnchor(from: tooLong))

        let legacyEndingInEpoch = NSFileProviderSyncAnchor(Data(repeating: 7, count: 15) + [ItemMapping.mappingEpoch])
        XCTAssertNil(ItemMapping.coreAnchor(from: legacyEndingInEpoch))
    }

    private func flags(write: Bool = false, addSubItems: Bool = false, organize: Bool = false) -> FpCapabilities {
        FpCapabilities(read: true, write: write, rename: organize, reparent: organize, delete: organize, addSubItems: addSubItems)
    }

    private let lock = [NSFileProviderItemDecorationIdentifier("tech.radiw.synonym.fileprovider.read-only")]

    func testD1FileWithoutWriteHasTheLock() {
        XCTAssertEqual(FileProviderItem(makeItem(capabilities: flags(organize: true))).decorations, lock)
        XCTAssertEqual(FileProviderItem(makeItem(capabilities: flags(addSubItems: true))).decorations, lock)
        XCTAssertEqual(FileProviderItem(makeItem(capabilities: flags(write: true))).decorations, [])
    }

    func testD2FolderWithoutAddingSubItemsHasTheLock() {
        XCTAssertEqual(FileProviderItem(makeItem(isFolder: true, capabilities: flags(organize: true))).decorations, lock)
        XCTAssertEqual(FileProviderItem(makeItem(isFolder: true, capabilities: flags(write: true))).decorations, lock)
        XCTAssertEqual(FileProviderItem(makeItem(isFolder: true, capabilities: flags(addSubItems: true))).decorations, [])
    }

    func testD3ViewRootFollowsTheFolderRule() {
        let writable = makeItem(parentId: "__root__", name: "My Drive", isFolder: true, capabilities: flags(write: true, addSubItems: true))
        let readOnly = makeItem(parentId: "__root__", name: "video", isFolder: true, capabilities: flags())

        XCTAssertEqual(FileProviderItem(writable).decorations, [])
        XCTAssertEqual(FileProviderItem(readOnly).decorations, lock)
    }

    func testD4DomainRootHasNoLock() {
        XCTAssertFalse(rootItem().capabilities.addSubItems)
        XCTAssertEqual(FileProviderItem(rootItem()).decorations, [])
    }

    func testD5InfoPlistsDeclareTheLockDecorationAndItsBadgeType() throws {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        func plist(_ path: String) throws -> [String: Any] {
            let data = try Data(contentsOf: repo.appendingPathComponent(path))
            return try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        }

        let nsExtension = try XCTUnwrap(plist("Extension/Info.plist")["NSExtension"] as? [String: Any])
        let decorations = try XCTUnwrap(nsExtension["NSFileProviderDecorations"] as? [[String: String]])
        XCTAssertEqual(decorations, [[
            "Identifier": "tech.radiw.synonym.fileprovider.read-only",
            "BadgeImageType": "tech.radiw.synonym.decoration.read-only",
            "Category": "Badge",
            "Label": "Read-only",
        ]])

        let exported = try XCTUnwrap(plist("App/Info.plist")["UTExportedTypeDeclarations"] as? [[String: Any]])
        XCTAssertEqual(exported.count, 1)
        XCTAssertEqual(exported.first?["UTTypeIdentifier"] as? String, "tech.radiw.synonym.decoration.read-only")
        XCTAssertEqual(exported.first?["UTTypeConformsTo"] as? [String], ["com.apple.icon-decoration.badge"])
        XCTAssertEqual(exported.first?["UTTypeIconFile"] as? String, "LockBadge.icns")
        XCTAssertTrue(FileManager.default.fileExists(atPath: repo.appendingPathComponent("App/Resources/LockBadge.icns").path))
    }

    func testContentTypeComesFromKindAndExtension() {
        XCTAssertEqual(FileProviderItem(makeItem(name: "dir", isFolder: true)).contentType, .folder)
        XCTAssertEqual(FileProviderItem(makeItem(name: "a.pdf")).contentType, .pdf)
        XCTAssertEqual(FileProviderItem(makeItem(name: "no-extension")).contentType, .data)
    }

    func testModificationCarriesOnlyChangedFields() throws {
        let item = FileProviderItem(makeItem(parentId: "789", name: "b.txt"))
        let contents = URL(fileURLWithPath: "/tmp/contents")

        let moved = try ItemMapping.modification(of: item, changedFields: [.parentItemIdentifier, .filename], contents: nil)
        let rewritten = try ItemMapping.modification(of: item, changedFields: [.contents], contents: contents)
        let tagged = try ItemMapping.modification(of: item, changedFields: [.tagData], contents: nil)

        XCTAssertEqual(moved, FpModify(newParent: "789", newName: "b.txt", content: false))
        XCTAssertEqual(rewritten, FpModify(newParent: nil, newName: nil, content: true))
        XCTAssertEqual(tagged, FpModify(newParent: nil, newName: nil, content: false))
    }
}
