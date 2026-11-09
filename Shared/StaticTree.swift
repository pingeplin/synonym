import FileProvider

public enum StaticContent: Equatable, Sendable {
    case text(String)
    case keychainValue
    case keychainValueDigest
}

public struct StaticItem: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case folder
        case file(StaticContent)
    }

    public let id: String
    public let parentID: String
    public let name: String
    public let kind: Kind

    public init(id: String, parentID: String, name: String, kind: Kind) {
        self.id = id
        self.parentID = parentID
        self.name = name
        self.kind = kind
    }
}

public struct StaticTree: Sendable {
    public static let rootID = NSFileProviderItemIdentifier.rootContainer.rawValue

    public static let spike = StaticTree(rootName: SpikeIdentifiers.domainDisplayName, files: [
        ("README.txt", .text("hm-synology-client spike")),
        ("empty.txt", .text("")),
        ("文件/報告.txt", .text("繁體中文內容")),
        ("nested/a/b/deep.txt", .text("deep")),
        ("diagnostics/keychain.txt", .keychainValue),
        ("diagnostics/rust.txt", .keychainValueDigest),
    ])

    private var items: [String: StaticItem]
    private var childIDs: [String: [String]]

    /// Builds a tree from slash-separated paths; intermediate folders are created implicitly.
    /// Each item's identifier is its path relative to the root.
    /// `rootName` must not be empty: File Provider rejects a root item without a filename.
    public init(rootName: String, files: [(path: String, content: StaticContent)]) {
        items = [Self.rootID: StaticItem(id: Self.rootID, parentID: Self.rootID, name: rootName, kind: .folder)]
        childIDs = [Self.rootID: []]
        for file in files {
            insert(path: file.path, content: file.content)
        }
    }

    public func item(for id: String) -> StaticItem? {
        items[id]
    }

    public func children(of id: String) -> [StaticItem]? {
        childIDs[id].map { ids in ids.compactMap { items[$0] } }
    }

    private mutating func insert(path: String, content: StaticContent) {
        let components = path.split(separator: "/").map(String.init)
        var parentID = Self.rootID
        for (index, name) in components.enumerated() {
            let id = components[...index].joined(separator: "/")
            let isLeaf = index == components.count - 1
            if items[id] == nil {
                items[id] = StaticItem(id: id, parentID: parentID, name: name, kind: isLeaf ? .file(content) : .folder)
                childIDs[parentID, default: []].append(id)
                if !isLeaf {
                    childIDs[id] = []
                }
            }
            parentID = id
        }
    }
}

/// The single lookup path for the extension's `item(for:)`, `enumerator(for:)` and `fetchContents`.
public func resolveItem(_ id: NSFileProviderItemIdentifier, in tree: StaticTree) throws -> StaticItem {
    guard let item = tree.item(for: id.rawValue) else {
        throw NSFileProviderError(.noSuchItem)
    }
    return item
}

/// The error returned by `createItem`, `modifyItem` and `deleteItem` of the read-only spike.
public func readOnlyError() -> Error {
    NSError(domain: NSCocoaErrorDomain, code: NSFeatureUnsupportedError)
}
