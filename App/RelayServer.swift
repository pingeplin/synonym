import Foundation
import Network
import Security
import Shared

/// Time and size limits of the relay. Tests make them small.
struct RelayLimits {
    var headBytes = 8192
    var headSeconds = 10.0
    var upstreamSeconds = 10.0
    var readySeconds = 5.0
    /// 0: the system picks the port. Production always uses 0.
    var port: UInt16 = 0
}

enum RelayFailure: String, Error {
    case alreadyStarted, listenFailed, fileNotWritten
}

/// The loopback HTTP CONNECT relay that opens the extension's connections to the NAS (spec
/// 2611.0008). It never decrypts: after `200` it copies bytes both ways. Decisions are in
/// `RelayPolicy.swift`; logs carry only session numbers, status codes, kinds and byte counts.
final class RelayServer: RelayHosting, TrafficCounting, @unchecked Sendable {
    private let file: URL
    private let random: RandomSource
    private let log: HostLogging
    private let limits: RelayLimits
    private let queue = DispatchQueue(label: "tech.radiw.synonym.relay")
    private let lock = NSLock()
    private var started = false
    private var listener: NWListener?
    private var token: RelayToken?
    private var targets: RelayTargetSource?
    private var sessions: [Int: RelaySession] = [:]
    private var lastSession = 0
    private let tally = TrafficTally()

    init(file: URL, random: RandomSource, log: HostLogging, limits: RelayLimits = RelayLimits()) {
        self.file = file
        self.random = random
        self.log = log
        self.limits = limits
    }

    /// Every tunnel since this object was created; `stop()` keeps them.
    var totals: TrafficTotals {
        tally.totals
    }

    /// TCP on 127.0.0.1 only, any port.
    static func listenerParameters() -> NWParameters {
        listenerParameters(port: .any)
    }

    private static func listenerParameters(port: NWEndpoint.Port) -> NWParameters {
        let parameters = NWParameters.tcp
        parameters.acceptLocalOnly = true
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: port)
        return parameters
    }

    /// A second `start` before `stop` throws `alreadyStarted`.
    func start(targets: RelayTargetSource) async throws -> UInt16 {
        let token = RelayToken(bytes: random.bytes(RelayToken.byteCount))
        let first = withLock {
            guard !started else { return false }
            started = true
            self.token = token
            self.targets = targets
            return true
        }
        guard first else { throw RelayFailure.alreadyStarted }
        let listener: NWListener
        do {
            listener = try NWListener(using: Self.listenerParameters(port: NWEndpoint.Port(rawValue: limits.port) ?? .any))
        } catch {
            reset()
            throw RelayFailure.listenFailed
        }
        listener.newConnectionHandler = { [weak self] connection in self?.accept(connection) }
        guard let port = await ready(listener) else {
            listener.cancel()
            reset()
            throw RelayFailure.listenFailed
        }
        do {
            try RelayFile.write(port: port, token: token, to: file)
        } catch {
            listener.cancel()
            reset()
            throw RelayFailure.fileNotWritten
        }
        withLock { self.listener = listener }
        return port
    }

    private func reset() {
        withLock {
            started = false
            token = nil
            targets = nil
        }
    }

    func stop() {
        let (listener, sessions, token) = withLock {
            defer {
                self.started = false
                self.listener = nil
                self.sessions = [:]
                self.token = nil
                self.targets = nil
            }
            return (self.listener, Array(self.sessions.values), self.token)
        }
        listener?.cancel()
        sessions.forEach { $0.cancel() }
        if let token, RelayFile.token(at: file) == token.hex {
            try? FileManager.default.removeItem(at: file)
        }
    }

    private func withLock<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    /// The bound port, or nil when the listener fails or is not ready in time.
    private func ready(_ listener: NWListener) async -> UInt16? {
        await withCheckedContinuation { (continuation: CheckedContinuation<UInt16?, Never>) in
            let once = Once(continuation)
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready: once.give(listener.port?.rawValue)
                case .failed, .waiting, .cancelled: once.give(nil)
                default: break
                }
            }
            listener.start(queue: queue)
            queue.asyncAfter(deadline: .now() + limits.readySeconds) { once.give(nil) }
        }
    }

    // MARK: Sessions

    private func accept(_ client: NWConnection) {
        let session = withLock { () -> RelaySession in
            lastSession += 1
            let session = RelaySession(id: lastSession, client: client, tally: tally)
            sessions[session.id] = session
            return session
        }
        client.start(queue: session.queue)
        Task { await serve(session) }
    }

    private func serve(_ session: RelaySession) async {
        let id = session.id
        let deadline = DispatchWorkItem { session.client.cancel() }
        session.queue.asyncAfter(deadline: .now() + limits.headSeconds, execute: deadline)
        let head = await session.readHead(limit: limits.headBytes)
        deadline.cancel()
        let (token, targets) = withLock { (self.token, self.targets) }
        switch head {
        case .closed:
            log.info("relay session=\(id) closed before a request")
            end(session)
        case .tooLarge:
            refuse(session, status: 400)
        case .head(let head, let rest):
            guard let request = ConnectRequest.parse(head: head) else {
                return refuse(session, status: 400)
            }
            guard request.method == "CONNECT" else {
                return refuse(session, status: 405)
            }
            guard let token, token.matches(proxyAuthorization: request.proxyAuthorization) else {
                return refuse(session, status: 407)
            }
            guard let port = request.port, !request.host.isEmpty else {
                return refuse(session, status: 400)
            }
            let allowList = RelayAllowList.isQuickConnectService(host: request.host, port: port)
                ? []
                : await targets?.relayTargets() ?? []
            let decision = RelayAllowList.evaluate(host: request.host, port: port, targets: allowList)
            guard decision.kind.isAllowed, let upstreamHost = decision.upstreamHost else {
                return refuse(session, status: 403, kind: decision.kind)
            }
            guard isActive(session) else { return }
            let host = RelayAllowList.endpointHost(upstreamHost)
            guard await session.connectUpstream(host: host, port: port, within: limits.upstreamSeconds) else {
                guard isActive(session) else { return }
                log.info("relay session=\(id) upstream failed status=502")
                return reply(session, status: 502)
            }
            log.info("relay session=\(id) allowed kind=\(decision.kind.rawValue)")
            session.relay(first: rest) { [weak self] up, down in
                self?.log.info("relay session=\(id) closed up=\(up) down=\(down)")
                self?.end(session)
            }
        }
    }

    private func refuse(_ session: RelaySession, status: Int, kind: RelayTargetKind? = nil) {
        log.info("relay session=\(session.id) refused status=\(status)" + (kind.map { " kind=\($0.rawValue)" } ?? ""))
        reply(session, status: status)
    }

    private func reply(_ session: RelaySession, status: Int) {
        session.close(sending: Self.response(status))
        end(session)
    }

    private func end(_ session: RelaySession) {
        withLock { _ = sessions.removeValue(forKey: session.id) }
    }

    /// False once `stop()` ran: such a session never opens an upstream connection.
    private func isActive(_ session: RelaySession) -> Bool {
        withLock { sessions[session.id] === session }
    }

    static func response(_ status: Int) -> Data {
        let (reason, extra): (String, String) = switch status {
        case 400: ("Bad Request", "")
        case 403: ("Forbidden", "")
        case 405: ("Method Not Allowed", "Allow: CONNECT\r\n")
        case 407: ("Proxy Authentication Required", "Proxy-Authenticate: Bearer\r\n")
        case 502: ("Bad Gateway", "")
        default: ("Error", "")
        }
        return Data("HTTP/1.1 \(status) \(reason)\r\n\(extra)Content-Length: 0\r\nConnection: close\r\n\r\n".utf8)
    }

    /// Resumes a continuation once.
    private final class Once<T>: @unchecked Sendable {
        private var continuation: CheckedContinuation<T, Never>?
        private let lock = NSLock()

        init(_ continuation: CheckedContinuation<T, Never>) {
            self.continuation = continuation
        }

        func give(_ value: T) {
            lock.lock()
            let pending = continuation
            continuation = nil
            lock.unlock()
            pending?.resume(returning: value)
        }
    }

    /// One client connection and, after a successful CONNECT, its upstream connection. Every
    /// callback runs on `queue`.
    private final class RelaySession: @unchecked Sendable {
        enum Head {
            case head(Data, rest: Data)
            case tooLarge
            case closed
        }

        let id: Int
        let client: NWConnection
        let queue = DispatchQueue(label: "tech.radiw.synonym.relay.session")
        private let tally: TrafficTally
        private var upstream: NWConnection?
        private var cancelled = false
        private var up = 0
        private var down = 0
        private var directionsDone = 0
        private var finished = false

        init(id: Int, client: NWConnection, tally: TrafficTally) {
            self.id = id
            self.client = client
            self.tally = tally
        }

        func readHead(limit: Int) async -> Head {
            let separator = Data("\r\n\r\n".utf8)
            var buffer = Data()
            while true {
                guard let chunk = await receive(on: client) else { return .closed }
                buffer.append(chunk)
                if let range = buffer.range(of: separator), range.upperBound <= buffer.startIndex + limit {
                    return .head(buffer[..<range.upperBound], rest: buffer[range.upperBound...])
                }
                if buffer.count > limit {
                    return .tooLarge
                }
            }
        }

        private func receive(on connection: NWConnection) async -> Data? {
            await withCheckedContinuation { continuation in
                connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { data, _, isComplete, error in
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

        /// False when the session was cancelled before or while connecting.
        func connectUpstream(host: NWEndpoint.Host, port: UInt16, within seconds: Double) async -> Bool {
            guard let port = NWEndpoint.Port(rawValue: port), !queue.sync(execute: { cancelled }) else { return false }
            let connection = NWConnection(host: host, port: port, using: .tcp)
            let ready = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                let once = Once(continuation)
                connection.stateUpdateHandler = { state in
                    switch state {
                    case .ready: once.give(true)
                    case .failed, .waiting, .cancelled: once.give(false)
                    default: break
                    }
                }
                connection.start(queue: queue)
                queue.asyncAfter(deadline: .now() + seconds) { once.give(false) }
            }
            let kept = queue.sync {
                guard ready, !cancelled else { return false }
                upstream = connection
                return true
            }
            if !kept {
                connection.cancel()
            }
            return kept
        }

        /// Sends `reply`, then the end of the stream, then closes.
        func close(sending reply: Data) {
            client.send(content: reply, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { [client] _ in
                client.cancel()
            })
        }

        func cancel() {
            queue.async { [self] in
                cancelled = true
                client.cancel()
                upstream?.cancel()
            }
        }

        /// `200`, then `first` to the upstream, then bytes both ways until both directions end
        /// or either side fails. `closed` runs once with the byte counts.
        func relay(first: Data, closed: @escaping @Sendable (Int, Int) -> Void) {
            queue.async { [self] in
                guard let upstream else { return }
                let finish: (Bool) -> Void = { [self] failed in
                    directionsDone += 1
                    guard !finished, failed || directionsDone == 2 else { return }
                    finished = true
                    client.cancel()
                    upstream.cancel()
                    closed(up, down)
                }
                let both = { [self] in
                    pump(from: client, to: upstream, count: { [self] in countUp($0) }, done: finish)
                    pump(from: upstream, to: client, count: { [self] in countDown($0) }, done: finish)
                }
                client.send(content: Data("HTTP/1.1 200 Connection Established\r\n\r\n".utf8), completion: .contentProcessed { [self] error in
                    guard error == nil else { return finish(true) }
                    guard !first.isEmpty else { return both() }
                    countUp(first.count)
                    upstream.send(content: first, completion: .contentProcessed { error in
                        guard error == nil else { return finish(true) }
                        both()
                    })
                })
            }
        }

        private func countUp(_ bytes: Int) {
            up += bytes
            tally.addUp(bytes)
        }

        private func countDown(_ bytes: Int) {
            down += bytes
            tally.addDown(bytes)
        }

        /// Receives the next chunk only after the previous one was sent (back-pressure). At the
        /// end of `source`, ends `sink` too.
        private func pump(from source: NWConnection, to sink: NWConnection, count: @escaping (Int) -> Void, done: @escaping (Bool) -> Void) {
            source.receive(minimumIncompleteLength: 1, maximumLength: 262_144) { [self] data, _, isComplete, error in
                if let data, !data.isEmpty {
                    count(data.count)
                    sink.send(content: data, completion: .contentProcessed { [self] sendError in
                        if sendError != nil {
                            done(true)
                        } else if isComplete {
                            sink.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .idempotent)
                            done(false)
                        } else {
                            pump(from: source, to: sink, count: count, done: done)
                        }
                    })
                } else if isComplete {
                    sink.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .idempotent)
                    done(false)
                } else if error != nil {
                    done(true)
                } else {
                    pump(from: source, to: sink, count: count, done: done)
                }
            }
        }
    }
}

/// The byte totals of every session of one relay. Safe from any thread.
final class TrafficTally: @unchecked Sendable {
    private let lock = NSLock()
    private var counted = TrafficTotals(up: 0, down: 0)

    var totals: TrafficTotals {
        lock.withLock { counted }
    }

    func addUp(_ bytes: Int) {
        lock.withLock { counted.up += UInt64(bytes) }
    }

    func addDown(_ bytes: Int) {
        lock.withLock { counted.down += UInt64(bytes) }
    }
}

struct SystemRandom: RandomSource {
    func bytes(_ count: Int) -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: count)
        let status = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
        precondition(status == errSecSuccess, "SecRandomCopyBytes failed")
        return bytes
    }
}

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
}
