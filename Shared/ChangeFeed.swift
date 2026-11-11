import FileProvider

/// The part of `SynCore` that answers change enumeration.
public protocol ChangeJournal {
    func currentAnchor() throws -> Data
    func changesSince(anchor: Data) throws -> FpChanges
}

extension SynCore: ChangeJournal {}

/// Change enumeration in the system's terms: its anchors carry the mapping epoch of `ItemMapping`.
public enum ChangeFeed {
    public struct Batch {
        public let changes: FpChanges
        public let next: NSFileProviderSyncAnchor
    }

    /// An anchor from another mapping epoch throws `syncAnchorExpired` without asking the journal;
    /// the system then lists every item again.
    public static func changes(in journal: ChangeJournal, since anchor: NSFileProviderSyncAnchor) throws -> Batch {
        guard let coreAnchor = ItemMapping.coreAnchor(from: anchor) else {
            throw NSFileProviderError(.syncAnchorExpired)
        }
        let changes = try journal.changesSince(anchor: coreAnchor)
        return Batch(changes: changes, next: ItemMapping.syncAnchor(forCoreAnchor: changes.nextAnchor))
    }

    public static func currentAnchor(of journal: ChangeJournal) -> NSFileProviderSyncAnchor? {
        (try? journal.currentAnchor()).map(ItemMapping.syncAnchor(forCoreAnchor:))
    }
}
