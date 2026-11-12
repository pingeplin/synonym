import Foundation

/// `relay.json`: `{"port": <u16>, "token": "<64 lowercase hex>"}`, mode 0600.
enum RelayFile {
    /// Writes a temporary file created with mode 0600 in the same folder, then renames it, so a
    /// reader never sees half a file.
    static func write(port: UInt16, token: RelayToken, to url: URL) throws {
        let temporary = url.deletingLastPathComponent().appendingPathComponent(".\(url.lastPathComponent).\(UUID().uuidString)")
        let data = Data(#"{"port": \#(port), "token": "\#(token.hex)"}"#.utf8)
        let descriptor = open(temporary.path, O_CREAT | O_EXCL | O_WRONLY, 0o600)
        guard descriptor >= 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        let written = data.withUnsafeBytes { Darwin.write(descriptor, $0.baseAddress, $0.count) }
        let closed = close(descriptor)
        guard written == data.count, closed == 0, rename(temporary.path, url.path) == 0 else {
            unlink(temporary.path)
            throw POSIXError(.EIO)
        }
    }

    /// The token in the file, lowercase; nil when there is no readable token.
    static func token(at url: URL) -> String? {
        guard let data = try? Data(contentsOf: url),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let token = json["token"] as? String
        else {
            return nil
        }
        return token.lowercased()
    }

    static func remove(at url: URL, ifTokenIs token: RelayToken) {
        if Self.token(at: url) == token.hex {
            try? FileManager.default.removeItem(at: url)
        }
    }
}
