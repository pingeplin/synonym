import Foundation
import Network

/// Opens a TCP connection to `host:port` and reads why its path is unsatisfied: Network
/// framework reports a Local Network privacy denial as `.localNetworkDenied` (TN3179).
public struct LocalNetworkCheck: Sendable {
    public init() {}

    public static let limit: TimeInterval = 5

    public func isDenied(host: String, port: UInt16) async -> Bool {
        guard let port = NWEndpoint.Port(rawValue: port) else { return false }
        let connection = NWConnection(host: NWEndpoint.Host(host), port: port, using: .tcp)
        let queue = DispatchQueue(label: "tech.radiw.synonym.local-network-check")
        return await withCheckedContinuation { continuation in
            let answer = Once(continuation, connection)
            connection.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    answer.give(false)
                case .waiting, .failed:
                    answer.give(connection.currentPath?.unsatisfiedReason == .localNetworkDenied)
                default:
                    break
                }
            }
            connection.start(queue: queue)
            queue.asyncAfter(deadline: .now() + Self.limit) {
                answer.give(connection.currentPath?.unsatisfiedReason == .localNetworkDenied)
            }
        }
    }

    /// Resumes the continuation once, then cancels the connection.
    private final class Once: @unchecked Sendable {
        private var continuation: CheckedContinuation<Bool, Never>?
        private let connection: NWConnection
        private let lock = NSLock()

        init(_ continuation: CheckedContinuation<Bool, Never>, _ connection: NWConnection) {
            self.continuation = continuation
            self.connection = connection
        }

        func give(_ denied: Bool) {
            lock.lock()
            let pending = continuation
            continuation = nil
            lock.unlock()
            guard let pending else { return }
            connection.cancel()
            pending.resume(returning: denied)
        }
    }
}

/// What the extension records about an unreachable server (spec 2611.0008). Through the
/// HostApp's relay, a direct check would only show the denial that the relay works around.
public enum UnreachableDiagnosis: Equatable {
    case viaRelay, checkLocalNetwork(host: String, port: UInt16), none

    public static func plan(for error: Error, target: ConnectTarget?, usesRelay: Bool) -> UnreachableDiagnosis {
        guard case .ServerUnreachable = error as? CoreError, case .direct(let host, let port, _) = target else {
            return .none
        }
        return usesRelay ? .viaRelay : .checkLocalNetwork(host: host, port: port)
    }
}
