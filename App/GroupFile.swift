import Foundation
import Shared

/// Files in the App Group container that `scripts/e2e.sh` exchanges with the command-line actions.
struct GroupFiles {
    static let resultName = "cli-result.txt"

    let container: URL

    static func shared() -> GroupFiles? {
        Identifiers.groupContainer().map(GroupFiles.init)
    }

    /// Replaces the previous result.
    func writeResult(_ line: String) throws {
        try Data(line.utf8).write(to: container.appendingPathComponent(Self.resultName), options: .atomic)
    }

    #if DEBUG
    static let devCredentialsName = "dev-credentials.env"

    /// Reads and at once deletes the test credentials; nil when the file does not exist.
    func takeDevCredentials() -> String? {
        let url = container.appendingPathComponent(Self.devCredentialsName)
        guard let data = try? Data(contentsOf: url) else {
            return nil
        }
        try? FileManager.default.removeItem(at: url)
        return String(decoding: data, as: UTF8.self)
    }

    static let serveLogName = "serve-log.txt"

    /// The relay log of `--serve`, read by scripts/e2e.sh.
    var serveLog: URL {
        container.appendingPathComponent(Self.serveLogName)
    }

    func deleteServeLog() {
        try? FileManager.default.removeItem(at: serveLog)
    }
    #endif
}
