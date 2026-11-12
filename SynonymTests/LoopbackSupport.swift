import Foundation
import Network
import XCTest

/// Real loopback sockets for the `RelayServer` tests (spec 2611.0008): an echo server and a
/// one-way server that stand in for the NAS, and a plain TCP client that stands in for the
/// extension.

/// A started listener on 127.0.0.1 with a port the system picked. It drops connections until the
/// caller sets `newConnectionHandler`.
private func loopbackListener(queue: DispatchQueue) async throws -> (listener: NWListener, port: UInt16) {
    let parameters = NWParameters.tcp
    parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
    let listener = try NWListener(using: parameters)
    let port: UInt16 = try await withCheckedThrowingContinuation { continuation in
        let once = ResumeOnce(continuation)
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready: once.resume(with: .success(listener.port?.rawValue ?? 0))
            case .failed(let error), .waiting(let error): once.resume(with: .failure(error))
            default: break
            }
        }
        listener.newConnectionHandler = { _ in }
        listener.start(queue: queue)
    }
    return (listener, port)
}

/// Echoes every byte on 127.0.0.1 and records what it accepted and received. Like a server,
/// it ends its side of a connection when the client ends its side.
final class EchoServer: @unchecked Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "test.echo")
    private let lock = NSLock()
    private var acceptedCount = 0
    private var receivedBytes = Data()
    private var eof = false
    private var connections: [NWConnection] = []

    let port: UInt16

    private init(listener: NWListener, port: UInt16) {
        self.listener = listener
        self.port = port
    }

    static func start() async throws -> EchoServer {
        let (listener, port) = try await loopbackListener(queue: DispatchQueue(label: "test.echo.listener"))
        let server = EchoServer(listener: listener, port: port)
        listener.newConnectionHandler = { [weak server] connection in server?.accept(connection) }
        return server
    }

    var accepted: Int { locked { acceptedCount } }
    var received: Data { locked { receivedBytes } }
    var sawEOF: Bool { locked { eof } }

    /// Closes every accepted connection.
    func closeConnections() {
        locked { connections }.forEach { $0.cancel() }
    }

    func stop() {
        listener.cancel()
        closeConnections()
    }

    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    private func accept(_ connection: NWConnection) {
        locked {
            acceptedCount += 1
            connections.append(connection)
        }
        connection.start(queue: queue)
        echo(connection)
    }

    private func finish(_ connection: NWConnection) {
        locked { eof = true }
        connection.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
            connection.cancel()
        })
    }

    private func echo(_ connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let data, !data.isEmpty {
                self.locked { self.receivedBytes.append(data) }
                connection.send(content: data, completion: .contentProcessed { _ in
                    if isComplete {
                        self.finish(connection)
                    } else {
                        self.echo(connection)
                    }
                })
            } else if isComplete {
                self.finish(connection)
            } else if error == nil {
                self.echo(connection)
            }
        }
    }
}

/// Sends `payload` to every connection it accepts on 127.0.0.1 and never reads.
final class OneWayServer: @unchecked Sendable {
    private let listener: NWListener
    private let payload: Data
    private let queue = DispatchQueue(label: "test.oneway")
    private let lock = NSLock()
    private var connections: [NWConnection] = []

    let port: UInt16

    private init(listener: NWListener, port: UInt16, payload: Data) {
        self.listener = listener
        self.port = port
        self.payload = payload
    }

    static func start(sending payload: Data) async throws -> OneWayServer {
        let (listener, port) = try await loopbackListener(queue: DispatchQueue(label: "test.oneway.listener"))
        let server = OneWayServer(listener: listener, port: port, payload: payload)
        listener.newConnectionHandler = { [weak server] connection in server?.accept(connection) }
        return server
    }

    func stop() {
        listener.cancel()
        lock.withLock { connections }.forEach { $0.cancel() }
    }

    private func accept(_ connection: NWConnection) {
        lock.withLock { connections.append(connection) }
        connection.start(queue: queue)
        connection.send(content: payload, completion: .idempotent)
    }
}

/// A TCP client that reads and writes raw bytes.
final class LoopbackClient: @unchecked Sendable {
    let connection: NWConnection
    private let queue = DispatchQueue(label: "test.client")
    private var buffer = Data()

    private init(connection: NWConnection) {
        self.connection = connection
    }

    /// nil when the connection is not ready within `seconds` (refused, waiting, failed).
    static func connect(port: UInt16, host: NWEndpoint.Host = .ipv4(.loopback), within seconds: Double = 2) async -> LoopbackClient? {
        let connection = NWConnection(host: host, port: NWEndpoint.Port(rawValue: port)!, using: .tcp)
        let client = LoopbackClient(connection: connection)
        let ready = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
            let once = ResumeOnce(continuation)
            let give: @Sendable (Bool) -> Void = { once.resume(with: .success($0)) }
            connection.stateUpdateHandler = { state in
                switch state {
                case .ready: give(true)
                case .failed, .waiting, .cancelled: give(false)
                default: break
                }
            }
            connection.start(queue: client.queue)
            client.queue.asyncAfter(deadline: .now() + seconds) { give(false) }
        }
        guard ready else {
            connection.cancel()
            return nil
        }
        return client
    }

    /// Whether a connection to 127.0.0.1:`port` is refused, trying again for up to `seconds`
    /// while it still succeeds.
    static func isRefused(port: UInt16, within seconds: Double = 1) async -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        repeat {
            guard let client = await connect(port: port, within: 0.5) else { return true }
            client.close()
            try? await Task.sleep(for: .milliseconds(50))
        } while Date() < deadline
        return false
    }

    func send(_ data: Data) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            connection.send(content: data, completion: .contentProcessed { _ in continuation.resume() })
        }
    }

    func send(_ text: String) async {
        await send(Data(text.utf8))
    }

    /// The next bytes; nil at the end of the stream or on an error.
    private func receiveChunk() async -> Data? {
        await withCheckedContinuation { continuation in
            connection.receive(minimumIncompleteLength: 1, maximumLength: 262_144) { data, _, isComplete, error in
                if let data, !data.isEmpty {
                    continuation.resume(returning: data)
                } else if isComplete || error != nil {
                    continuation.resume(returning: nil)
                } else {
                    continuation.resume(returning: Data())
                }
            }
        }
    }

    /// The status code and head of the reply; bytes after the head stay buffered.
    func readResponse() async -> (status: Int, head: String)? {
        let separator = Data("\r\n\r\n".utf8)
        while buffer.range(of: separator) == nil {
            guard let chunk = await receiveChunk() else { return nil }
            buffer.append(chunk)
        }
        let range = buffer.range(of: separator)!
        let head = String(decoding: buffer[..<range.upperBound], as: UTF8.self)
        buffer = Data(buffer[range.upperBound...])
        let status = head.split(separator: " ").dropFirst().first.flatMap { Int($0) } ?? 0
        return (status, head)
    }

    /// Exactly `count` bytes, or fewer when the stream ends first.
    func read(count: Int) async -> Data {
        while buffer.count < count {
            guard let chunk = await receiveChunk() else { break }
            buffer.append(chunk)
        }
        let taken = buffer.prefix(count)
        buffer = Data(buffer.dropFirst(taken.count))
        return Data(taken)
    }

    /// Whether the stream ends (after any buffered bytes) within `seconds`.
    func readsEOF(within seconds: Double = 2) async -> Bool {
        let task = Task { () -> Bool in
            while let chunk = await self.receiveChunk() {
                if Task.isCancelled { return false }
                _ = chunk
            }
            return true
        }
        let timeout = Task {
            guard (try? await Task.sleep(for: .milliseconds(Int(seconds * 1000)))) != nil else { return }
            self.connection.cancel()
        }
        let ended = await task.value
        timeout.cancel()
        return ended && connection.state != .cancelled
    }

    func close() {
        connection.cancel()
    }
}

/// Resumes a continuation at most once.
final class ResumeOnce<T, E: Error>: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<T, E>?

    init(_ continuation: CheckedContinuation<T, E>) {
        self.continuation = continuation
    }

    func resume(with result: Result<T, E>) {
        let pending = lock.withLock {
            defer { continuation = nil }
            return continuation
        }
        pending?.resume(with: result)
    }
}

/// Polls `condition` until it holds or `seconds` pass.
func eventually(within seconds: Double = 2, _ condition: () -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(seconds)
    while Date() < deadline {
        if condition() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return condition()
}
