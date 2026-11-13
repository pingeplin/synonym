import Foundation

/// `activity.json` in the App Group container, mode 0600 (design 2611.0009).
public struct ActivityFile: ActivityReading, ActivityWriting {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    public func read() -> ActivitySnapshot? {
        guard let data = try? Data(contentsOf: url),
              let snapshot = try? JSONDecoder().decode(ActivitySnapshot.self, from: data),
              snapshot.version == ActivitySnapshot.currentVersion
        else {
            return nil
        }
        return snapshot
    }

    /// Writes a temporary file created with mode 0600 in the same folder, then renames it, so a
    /// reader never sees half a file.
    public func write(_ snapshot: ActivitySnapshot) throws {
        let data = try JSONEncoder().encode(snapshot.trimmed())
        let temporary = url.deletingLastPathComponent().appendingPathComponent(".\(url.lastPathComponent).\(UUID().uuidString)")
        let descriptor = open(temporary.path, O_CREAT | O_EXCL | O_WRONLY, 0o600)
        guard descriptor >= 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        let written = data.withUnsafeBytes { Darwin.write(descriptor, $0.baseAddress, $0.count) }
        let closed = close(descriptor)
        guard written == data.count, closed == 0, rename(temporary.path, url.path) == 0 else {
            unlink(temporary.path)
            throw POSIXError(.EIO)
        }
    }

    public func remove() {
        try? FileManager.default.removeItem(at: url)
    }
}
