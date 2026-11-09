import Foundation
import Shared

/// A file in the app group container, read by scripts/spike/e2e.sh.
struct GroupFile {
    static let result = GroupFile(name: "hostapp-result.txt")
    static let domainPath = GroupFile(name: "domain-path.txt")

    let name: String

    func write(_ text: String) throws {
        try Data(text.utf8).write(to: url(), options: .atomic)
    }

    /// Succeeds when the file does not exist.
    func remove() throws {
        let url = try url()
        if FileManager.default.fileExists(atPath: url.path) {
            try FileManager.default.removeItem(at: url)
        }
    }

    private func url() throws -> URL {
        guard let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: SpikeIdentifiers.appGroup) else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey: "no app group container \(SpikeIdentifiers.appGroup)"])
        }
        return container.appendingPathComponent(name)
    }
}
