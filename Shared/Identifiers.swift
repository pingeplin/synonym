import FileProvider

public enum Identifiers {
    /// `SYNONYM_ID` in project.yml: the Debug build is the separate app `tech.radiw.synonym.dev`.
    /// Its domain needs its own display name too: the CloudStorage folder is
    /// `<bundle name>-<domain display name>`, and both builds have the bundle name "Synonym".
    #if DEBUG
    static let synonymID = "tech.radiw.synonym.dev"
    public static let domainDisplayName = "Synonym Dev"
    #else
    static let synonymID = "tech.radiw.synonym"
    public static let domainDisplayName = "Synonym"
    #endif
    public static let appGroup = "5Q458ND242.\(synonymID)"
    public static let keychainAccessGroup = "5Q458ND242.\(synonymID).shared"
    public static let keychainService = "tech.radiw.synonym.account"
    public static let logSubsystem = "tech.radiw.synonym"
    public static let errorDomain = "tech.radiw.synonym"
    public static let domainID = "synonym"
    public static let spikeDomainID = "spike"
    public static let spikeDomainDisplayName = "Synonym Spike"
    public static let spikeKeychainService = "synonym-spike"
    /// `sync-core`'s `ROOT_CONTAINER`.
    public static let rootContainer = "__root__"
    public static let defaultPageSize: UInt32 = 500
    /// The HostApp's loopback relay: `{"port": <u16>, "token": "<64 hex>"}` (spec 2611.0008).
    public static let relayFileName = "relay.json"
    /// What the extension transfers and what failed (design 2611.0009).
    public static let activityFileName = "activity.json"

    public static func groupContainer() -> URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
    }

    /// `<group container>/Library/Application Support/Synonym/sync.sqlite`.
    public static func storeURL(in container: URL) -> URL {
        container.appendingPathComponent("Library/Application Support/Synonym/sync.sqlite")
    }

    /// `<group container>/activity.json`, next to `relay.json`.
    public static func activityURL(in container: URL) -> URL {
        container.appendingPathComponent(activityFileName)
    }

    /// `<group container>/relay.json`, next to `cli-result.txt`.
    public static func relayURL(in container: URL) -> URL {
        container.appendingPathComponent(relayFileName)
    }
}
