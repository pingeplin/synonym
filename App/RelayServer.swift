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
        if let token {
            RelayFile.remove(at: file, ifTokenIs: token)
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
            let once = ContinuationOnce(continuation)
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
}
