import FileProvider
import Shared
import XCTest

final class StaticTreeTests: XCTestCase {
    private let tree = StaticTree(rootName: "Root", files: [
        ("top.txt", .text("top")),
        ("folder/inner.txt", .text("inner")),
    ])

    func testItemForUnknownIdentifierIsNil() {
        XCTAssertNil(tree.item(for: "missing.txt"))
    }

    func testChildrenOfUnknownIdentifierIsNil() {
        XCTAssertNil(tree.children(of: "missing"))
    }

    func testChildrenOfFileIsNil() {
        XCTAssertNil(tree.children(of: "top.txt"))
    }

    func testChildrenOfRootListsTopLevelItems() {
        let names = tree.children(of: StaticTree.rootID)?.map(\.name)

        XCTAssertEqual(names, ["top.txt", "folder"])
    }

    func testChildrenOfImplicitFolderListsItsFile() {
        let children = tree.children(of: "folder")

        XCTAssertEqual(children, [
            StaticItem(id: "folder/inner.txt", parentID: "folder", name: "inner.txt", kind: .file(.text("inner"))),
        ])
    }

    func testResolveUnknownIdentifierThrowsNoSuchItem() {
        XCTAssertThrowsError(try resolveItem(NSFileProviderItemIdentifier("missing.txt"), in: tree)) { error in
            XCTAssertEqual((error as? NSFileProviderError)?.code, .noSuchItem)
        }
    }

    func testResolveRootContainerReturnsRootFolder() throws {
        let item = try resolveItem(.rootContainer, in: tree)

        XCTAssertEqual(item.id, NSFileProviderItemIdentifier.rootContainer.rawValue)
        XCTAssertEqual(item.name, "Root")
        XCTAssertEqual(item.kind, .folder)
    }

    func testResolveExistingIdentifierReturnsItem() throws {
        let item = try resolveItem(NSFileProviderItemIdentifier("folder/inner.txt"), in: tree)

        XCTAssertEqual(item.name, "inner.txt")
        XCTAssertEqual(item.parentID, "folder")
        XCTAssertEqual(item.kind, .file(.text("inner")))
    }

    func testSpikeTreeRootHasFilename() throws {
        let root = try resolveItem(.rootContainer, in: .spike)

        XCTAssertFalse(root.name.isEmpty)
    }

    func testReadOnlyErrorIsFeatureUnsupported() {
        let error = readOnlyError() as NSError

        XCTAssertEqual(error.domain, NSCocoaErrorDomain)
        XCTAssertEqual(error.code, NSFeatureUnsupportedError)
    }
}
