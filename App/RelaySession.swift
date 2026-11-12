import Foundation
import Network

/// One client connection and, after a successful CONNECT, its upstream connection. Every
/// callback runs on `queue`.
final class RelaySession: @unchecked Sendable {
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
            let once = ContinuationOnce(continuation)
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
