#if DEBUG
import Foundation

/// The relay log of `--serve`: each line goes to `base`, then is appended to `file`, which
/// scripts/e2e.sh reads. The relay's lines never contain an address or the token.
final class ServeLog: HostLogging, @unchecked Sendable {
    private let base: HostLogging
    private let file: URL
    private let lock = NSLock()

    init(base: HostLogging, file: URL) {
        self.base = base
        self.file = file
    }

    func info(_ message: String) {
        base.info(message)
        append(message)
    }

    func warn(_ message: String) {
        base.warn(message)
        append(message)
    }

    private func append(_ line: String) {
        lock.lock()
        defer { lock.unlock() }
        let data = Data((line + "\n").utf8)
        guard let handle = try? FileHandle(forWritingTo: file) else {
            try? data.write(to: file)
            return
        }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: data)
    }
}
#endif
