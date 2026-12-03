import Network
import Shared
import XCTest

/// The `RelayServer` scenarios of spec 2611.0008: the loopback CONNECT relay, with real sockets on 127.0.0.1.
final class RelayServerTests: XCTestCase {
    private var folder: URL!
    private var echo: EchoServer!
    private var relay: RelayServer?

    /// 32 bytes 0x00…0x1f; the test writes their hex out itself.
    private static let tokenBytes = (0..<32).map { UInt8($0) }
    private static let tokenHex = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("synonym-relay-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        echo = try await EchoServer.start()
    }

    override func tearDown() async throws {
        relay?.stop()
        echo.stop()
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
        try? FileManager.default.removeItem(at: folder)
    }

    private var relayFile: URL {
        folder.appendingPathComponent("relay.json")
    }

    private var echoTarget: RelayTarget {
        RelayTarget(host: "127.0.0.1", port: echo.port)
    }

    private func startRelay(
        targets: [RelayTarget],
        limits: RelayLimits = RelayLimits(),
        random: RandomSource = FixedRandom(bytes: tokenBytes)
    ) async throws -> (port: UInt16, log: LineLog, source: FixedTargets) {
        let log = LineLog()
        let source = FixedTargets(targets)
        let relay = RelayServer(file: relayFile, random: random, log: log, limits: limits)
        self.relay = relay
        let port = try await relay.start(targets: source)
        return (port, log, source)
    }

    private func connect(_ port: UInt16) async throws -> LoopbackClient {
        let client = await LoopbackClient.connect(port: port)
        return try XCTUnwrap(client, "the relay must accept on 127.0.0.1")
    }

    private func connectRequest(_ authority: String, authorization: String? = "Bearer \(tokenHex)", header: String = "Proxy-Authorization") -> String {
        let auth = authorization.map { "\(header): \($0)\r\n" } ?? ""
        return "CONNECT \(authority) HTTP/1.1\r\nHost: \(authority)\r\n\(auth)\r\n"
    }

    // MARK: "Relay binds to IPv4 loopback only"

    func testListensOnIPv4LoopbackOnly() async throws {
        let (port, _, _) = try await startRelay(targets: [])

        let v4 = await LoopbackClient.connect(port: port)
        let v6 = await LoopbackClient.connect(port: port, host: .ipv6(.loopback), within: 1)

        XCTAssertNotNil(v4)
        XCTAssertNil(v6)
        v4?.close()
        v6?.close()
    }

    func testListenerParametersRequire127001AndLocalOnly() {
        let parameters = RelayServer.listenerParameters()

        XCTAssertEqual(parameters.requiredLocalEndpoint, .hostPort(host: .ipv4(.loopback), port: .any))
        XCTAssertTrue(parameters.acceptLocalOnly)
    }

    // MARK: "Wrong token gets 407"

    func testWrongOrMissingTokenGets407AndNoUpstream() async throws {
        let (port, log, _) = try await startRelay(targets: [echoTarget])
        let authority = "127.0.0.1:\(echo.port)"
        let basic = Data("x:\(Self.tokenHex)".utf8).base64EncodedString()
        let cases: [String?] = [
            nil,
            "Bearer \(Self.tokenHex.dropLast())0",
            "Bearer \(Self.tokenHex.dropLast())",
            "Basic \(basic)",
        ]
        for authorization in cases {
            let client = try await connect(port)
            await client.send(connectRequest(authority, authorization: authorization))

            let reply = await client.readResponse()
            let ended = await client.readsEOF()

            XCTAssertEqual(reply?.status, 407, "\(authorization ?? "none")")
            XCTAssertTrue(ended, "\(authorization ?? "none")")
            client.close()
        }
        XCTAssertEqual(echo.accepted, 0)
        XCTAssertEqual(log.lines.filter { $0.hasSuffix("refused status=407") }.count, 4)
    }

    func testHeaderNameIsMatchedWithoutCase() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let client = try await connect(port)

        await client.send(connectRequest("127.0.0.1:\(echo.port)", header: "proxy-authorization"))
        let reply = await client.readResponse()

        XCTAssertEqual(reply?.status, 200)
        client.close()
    }

    // MARK: "Token match is exact"

    func testTokenMatchesOnlyTheExactBearerValue() {
        let token = RelayToken(bytes: Self.tokenBytes)
        let lastChanged = String(Self.tokenHex.dropLast()) + "e"

        XCTAssertTrue(token.matches(proxyAuthorization: "Bearer \(Self.tokenHex)"))
        for value in ["bearer \(Self.tokenHex)", "Bearer \(lastChanged)", "Bearer \(Self.tokenHex.dropLast())", Self.tokenHex, ""] {
            XCTAssertFalse(token.matches(proxyAuthorization: value), value)
        }
        XCTAssertFalse(token.matches(proxyAuthorization: nil))
    }

    func testTokenDescriptionHidesTheBytes() {
        let token = RelayToken(bytes: Self.tokenBytes)

        var dumped = ""
        dump(token, to: &dumped)

        XCTAssertEqual(token.hex, Self.tokenHex)
        XCTAssertEqual(String(describing: token), "RelayToken([REDACTED])")
        XCTAssertEqual(String(reflecting: token), "RelayToken([REDACTED])")
        XCTAssertEqual(Mirror(reflecting: token).children.count, 0)
        XCTAssertFalse(dumped.contains("31") || dumped.contains("0a0b0c") || dumped.contains("bytes"), dumped)
    }

    // MARK: "Only CONNECT is accepted"

    /// The method is checked before the token, so a request without a valid token also gets 405.
    func testOnlyConnectIsAccepted() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let authorizations = ["Proxy-Authorization: Bearer \(Self.tokenHex)\r\n", "", "Proxy-Authorization: Bearer wrong\r\n"]
        for line in ["GET http://x/ HTTP/1.1", "POST / HTTP/1.1", "OPTIONS * HTTP/1.1"] {
            for authorization in authorizations {
                let client = try await connect(port)
                await client.send("\(line)\r\nHost: x\r\n\(authorization)\r\n")

                let reply = await client.readResponse()
                let ended = await client.readsEOF()

                XCTAssertEqual(reply?.status, 405, "\(line) \(authorization)")
                XCTAssertTrue(reply?.head.contains("\r\nAllow: CONNECT\r\n") == true, line)
                XCTAssertTrue(ended, line)
                client.close()
            }
        }
        XCTAssertEqual(echo.accepted, 0)
    }

    // MARK: "Relay forwards bytes both ways"

    func testRelaysBytesBothWaysInOrder() async throws {
        let (port, log, _) = try await startRelay(targets: [echoTarget])
        let client = try await connect(port)
        let early = Data("EARLY-BYTES".utf8)
        let payload = Data((0..<(1 << 20)).map { _ in UInt8.random(in: 0...255) })

        await client.send(Data(connectRequest("127.0.0.1:\(echo.port)").utf8) + early)
        let reply = await client.readResponse()
        let echoedEarly = await client.read(count: early.count)
        await client.send(payload)
        let echoed = await client.read(count: payload.count)
        client.close()
        let upstreamSawEOF = await eventually { self.echo.sawEOF }
        let closedLogged = await eventually { log.lines.contains { $0.contains(" closed up=") } }

        XCTAssertEqual(reply?.status, 200)
        XCTAssertEqual(echoedEarly, early)
        XCTAssertEqual(echoed, payload)
        XCTAssertEqual(echo.received.prefix(early.count), early, "bytes sent with the head reach the server first")
        XCTAssertTrue(upstreamSawEOF)
        XCTAssertTrue(closedLogged)
        let lines = log.lines
        XCTAssertTrue(lines.contains { $0.hasSuffix("allowed kind=listed") }, "\(lines)")
        let closed = try XCTUnwrap(lines.first { $0.contains(" closed up=") })
        XCTAssertTrue(closed.contains("up=\(early.count + payload.count)") && closed.contains("down=\(early.count + payload.count)"), closed)
        for line in lines {
            XCTAssertFalse(line.contains("127.0.0.1") || line.contains(String(echo.port)) || line.contains(Self.tokenHex), line)
        }
    }

    // MARK: "Relay counts tunneled bytes"

    /// A new tunnel to the echo server that sends `count` bytes and reads them back.
    private func exchange(_ count: Int, through port: UInt16) async throws {
        let client = try await connect(port)
        let payload = Data((0..<count).map { UInt8(truncatingIfNeeded: $0) })
        await client.send(connectRequest("127.0.0.1:\(echo.port)"))
        let reply = await client.readResponse()
        await client.send(payload)
        let echoed = await client.read(count: count)
        client.close()
        XCTAssertEqual(reply?.status, 200)
        XCTAssertEqual(echoed, payload)
    }

    /// The totals once they are `expected`, or what they are after 1 second.
    private func totals(of relay: RelayServer, waitingFor expected: TrafficTotals) async -> TrafficTotals {
        _ = await eventually(within: 1) { relay.totals == expected }
        return relay.totals
    }

    func testTotalsAddUpAcrossTunnels() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let relay = try XCTUnwrap(self.relay)
        let atStart = relay.totals

        try await exchange(1000, through: port)
        let afterFirst = await totals(of: relay, waitingFor: TrafficTotals(up: 1000, down: 1000))
        try await exchange(500, through: port)
        let afterSecond = await totals(of: relay, waitingFor: TrafficTotals(up: 1500, down: 1500))

        XCTAssertEqual(atStart, TrafficTotals(up: 0, down: 0))
        XCTAssertEqual(afterFirst, TrafficTotals(up: 1000, down: 1000))
        XCTAssertEqual(afterSecond, TrafficTotals(up: 1500, down: 1500))
    }

    func testRefusedRequestAndStopKeepTheTotals() async throws {
        let (port, log, _) = try await startRelay(targets: [echoTarget])
        let relay = try XCTUnwrap(self.relay)
        try await exchange(1000, through: port)
        try await exchange(500, through: port)
        let counted = await totals(of: relay, waitingFor: TrafficTotals(up: 1500, down: 1500))
        let tunnelsClosed = await eventually { log.lines.filter { $0.contains(" closed up=") }.count == 2 }

        let client = try await connect(port)
        await client.send(Data(connectRequest("127.0.0.1:\(echo.port)", authorization: "Bearer wrong").utf8) + Data(count: 64))
        let reply = await client.readResponse()
        let ended = await client.readsEOF()
        client.close()
        let afterRefusal = relay.totals
        relay.stop()

        XCTAssertEqual(counted, TrafficTotals(up: 1500, down: 1500))
        XCTAssertTrue(tunnelsClosed)
        XCTAssertEqual(reply?.status, 407)
        XCTAssertTrue(ended)
        XCTAssertEqual(afterRefusal, TrafficTotals(up: 1500, down: 1500))
        XCTAssertEqual(relay.totals, TrafficTotals(up: 1500, down: 1500))
        XCTAssertFalse(log.lines.contains { $0.contains("1500") }, "the totals are not logged")
    }

    func testBytesThatArriveWithTheHeadCountAsUpload() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let relay = try XCTUnwrap(self.relay)
        let client = try await connect(port)
        let early = Data("EARLY-BYTES".utf8)

        await client.send(Data(connectRequest("127.0.0.1:\(echo.port)").utf8) + early)
        let reply = await client.readResponse()
        let echoed = await client.read(count: early.count)
        let counted = await totals(of: relay, waitingFor: TrafficTotals(up: 11, down: 11))
        client.close()

        XCTAssertEqual(reply?.status, 200)
        XCTAssertEqual(echoed, early)
        XCTAssertEqual(counted, TrafficTotals(up: 11, down: 11))
    }

    func testOneWayUpstreamCountsOnlyAsDownload() async throws {
        let upstream = try await OneWayServer.start(sending: Data(repeating: 0x5a, count: 300))
        defer { upstream.stop() }
        let (port, _, _) = try await startRelay(targets: [RelayTarget(host: "127.0.0.1", port: upstream.port)])
        let relay = try XCTUnwrap(self.relay)
        let client = try await connect(port)

        await client.send(connectRequest("127.0.0.1:\(upstream.port)"))
        let reply = await client.readResponse()
        let received = await client.read(count: 300)
        let counted = await totals(of: relay, waitingFor: TrafficTotals(up: 0, down: 300))
        client.close()

        XCTAssertEqual(reply?.status, 200)
        XCTAssertEqual(received.count, 300)
        XCTAssertEqual(counted, TrafficTotals(up: 0, down: 300))
    }

    // MARK: "Malformed request gets 400"

    func testMalformedRequestsGet400() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget], limits: RelayLimits(headBytes: 1024))
        let heads = [
            connectRequest("nas.example"),
            connectRequest("nas.example:0"),
            connectRequest("nas.example:70000"),
            "hello\r\n\r\n",
            String(repeating: "x", count: 2048),
        ]
        for head in heads {
            let client = try await connect(port)
            await client.send(head)

            let reply = await client.readResponse()
            let ended = await client.readsEOF()

            XCTAssertEqual(reply?.status, 400, String(head.prefix(40)))
            XCTAssertTrue(ended, String(head.prefix(40)))
            client.close()
        }
    }

    /// The order of the checks: request line (400), method (405), token (407), target (400).
    func testChecksRunInTheSpecifiedOrder() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let cases: [(String, Int)] = [
            ("hello\r\nProxy-Authorization: Bearer wrong\r\n\r\n", 400),
            ("GET nas.example:0 HTTP/1.1\r\nProxy-Authorization: Bearer wrong\r\n\r\n", 405),
            (connectRequest("nas.example:0", authorization: "Bearer wrong"), 407),
            (connectRequest("nas.example:0", authorization: nil), 407),
            (connectRequest("nas.example:0"), 400),
            (connectRequest("[global.quickconnect.to]:443"), 400),
            (connectRequest("[::ffff:127.0.0.1%.quickconnect.to]:443"), 400),
        ]
        for (head, expected) in cases {
            let client = try await connect(port)
            await client.send(head)

            let reply = await client.readResponse()

            XCTAssertEqual(reply?.status, expected, String(head.prefix(60)))
            client.close()
        }
        XCTAssertEqual(echo.accepted, 0)
    }

    func testBracketsHoldOnlyAnIPv6AddressWithoutScope() {
        func parse(_ target: String) -> ConnectRequest? {
            ConnectRequest.parse(head: Data("CONNECT \(target) HTTP/1.1\r\n\r\n".utf8))
        }

        XCTAssertEqual(parse("[fe80::1]:443")?.port, 443)
        XCTAssertEqual(parse("[fe80::1]:443")?.host, "fe80::1")
        XCTAssertNil(parse("[::ffff:127.0.0.1%.quickconnect.to]:443")?.port)
        XCTAssertNil(parse("[fe80::1%en0]:443")?.port)
        XCTAssertNil(parse("[global.quickconnect.to]:443")?.port)
        XCTAssertNil(parse("[fe80::1:443")?.port)
    }

    func testIncompleteHeadIsClosedAfterTheTimeLimit() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget], limits: RelayLimits(headSeconds: 0.2))
        let client = try await connect(port)
        let started = Date()

        await client.send("CONNECT")
        let reply = await client.readResponse()
        let elapsed = Date().timeIntervalSince(started)

        XCTAssertNil(reply)
        XCTAssertGreaterThanOrEqual(elapsed, 0.15)
        XCTAssertLessThan(elapsed, 1.5)
    }

    func testAClientThatClosesAtOnceDoesNotStopTheRelay() async throws {
        let (port, _, _) = try await startRelay(targets: [echoTarget])
        let probe = try await connect(port)
        probe.close()
        try await Task.sleep(for: .milliseconds(100))

        let client = try await connect(port)
        await client.send(connectRequest("127.0.0.1:\(echo.port)"))
        let reply = await client.readResponse()

        XCTAssertEqual(reply?.status, 200)
        client.close()
    }

    // MARK: "Allow list decides each target"

    func testAllowListDecisions() {
        let targets = [RelayTarget(host: "nas.example", port: 5001), RelayTarget(host: "10.0.0.10", port: 5443)]
        let table: [(String, UInt16, RelayTargetKind)] = [
            ("NAS.Example", 5001, .listed),
            ("10.0.0.10", 5443, .listed),
            ("global.quickconnect.to", 443, .quickConnectService),
            ("mynas.tw3.quickconnect.to", 443, .quickConnectService),
            ("nas.example", 5002, .hostName),
            ("10.0.0.10", 5001, .ipLiteral),
            ("fe80::1", 443, .ipLiteral),
            ("quickconnect.to", 443, .hostName),
            ("global.quickconnect.to", 5443, .hostName),
            ("evilquickconnect.to", 443, .hostName),
            ("global.quickconnect.to.evil.example", 443, .hostName),
            ("abc.direct.quickconnect.to", 5443, .hostName),
            ("::ffff:127.0.0.1%.quickconnect.to", 443, .ipLiteral),
            ("::ffff:10.0.0.10%.quickconnect.to", 443, .ipLiteral),
            ("nas%en0.quickconnect.to", 443, .hostName),
            ("[global.quickconnect.to]", 443, .hostName),
            ("quickconnect.to.evil.com", 443, .hostName),
            ("global.quickconnect.to.", 443, .hostName),
            (".quickconnect.to", 443, .hostName),
            ("10-0-0-10.abc.direct.quickconnect.to", 443, .hostName),
            ("192.168.1.9", 443, .ipLiteral),
            ("nas.example ", 5001, .hostName),
        ]
        for (host, port, expected) in table {
            XCTAssertEqual(RelayAllowList.decide(host: host, port: port, targets: targets), expected, "\(host):\(port)")
        }
    }


    func testSmartDNSNamesPassOnlyWhenListed() {
        let smartDNS = RelayTarget(host: "10-0-0-10.abc.direct.quickconnect.to", port: 443)

        XCTAssertEqual(RelayAllowList.decide(host: smartDNS.host, port: 443, targets: []), .hostName)
        XCTAssertEqual(RelayAllowList.decide(host: "10-0-0-10.ABC.direct.quickconnect.to", port: 443, targets: [smartDNS]), .listed)
    }

    func testOnlyASCIICaseIsIgnored() {
        let targets = [RelayTarget(host: "strasse.example", port: 5001)]

        XCTAssertEqual(RelayAllowList.decide(host: "STRASSE.example", port: 5001, targets: targets), .listed)
        XCTAssertEqual(RelayAllowList.decide(host: "straße.example", port: 5001, targets: targets), .hostName)
        XCTAssertEqual(RelayAllowList.decide(host: "strasse.example", port: 5001, targets: [RelayTarget(host: "straße.example", port: 5001)]), .hostName)
        XCTAssertEqual(RelayAllowList.decide(host: "Ｓtrasse.example", port: 5001, targets: targets), .hostName)
    }

    func testUpstreamHostIsTheEntryOrTheValidatedName() {
        let targets = [RelayTarget(host: "nas.example", port: 5001), RelayTarget(host: "10.0.0.10", port: 5443)]

        XCTAssertEqual(RelayAllowList.evaluate(host: "NAS.Example", port: 5001, targets: targets).upstreamHost, "nas.example")
        XCTAssertEqual(RelayAllowList.evaluate(host: "10.0.0.10", port: 5443, targets: targets).upstreamHost, "10.0.0.10")
        XCTAssertEqual(RelayAllowList.evaluate(host: "Global.QuickConnect.TO", port: 443, targets: []).upstreamHost, "global.quickconnect.to")
        XCTAssertNil(RelayAllowList.evaluate(host: "::ffff:127.0.0.1%.quickconnect.to", port: 443, targets: targets).upstreamHost)
        XCTAssertEqual(RelayAllowList.endpointHost("10.0.0.10"), .ipv4(IPv4Address("10.0.0.10")!))
        XCTAssertEqual(RelayAllowList.endpointHost("global.quickconnect.to"), .name("global.quickconnect.to", nil))
    }

    // MARK: "Unlisted target gets 403"

    func testTargetNotInTheAllowListGets403AndNoUpstream() async throws {
        let (port, log, source) = try await startRelay(targets: [])
        let client = try await connect(port)

        await client.send(connectRequest("127.0.0.1:\(echo.port)"))
        let reply = await client.readResponse()
        let ended = await client.readsEOF()

        XCTAssertEqual(reply?.status, 403)
        XCTAssertTrue(ended)
        XCTAssertEqual(echo.accepted, 0)
        XCTAssertEqual(source.calls, 1)
        XCTAssertTrue(log.lines.contains { $0.hasSuffix("refused status=403 kind=ipLiteral") }, "\(log.lines)")
        for line in log.lines {
            XCTAssertFalse(line.contains("127.0.0.1") || line.contains(String(echo.port)), line)
        }
        client.close()
    }

    func testHostNameIsLoggedOnlyAsItsKind() async throws {
        let (port, log, _) = try await startRelay(targets: [])
        let client = try await connect(port)

        await client.send(connectRequest("secret-host.example:5001"))
        let reply = await client.readResponse()

        XCTAssertEqual(reply?.status, 403)
        XCTAssertTrue(log.lines.contains { $0.hasSuffix("refused status=403 kind=hostName") }, "\(log.lines)")
        XCTAssertFalse(log.lines.contains { $0.contains("secret-host") })
        client.close()
    }

    func testScopedOrPercentHostsNeverReachAnUpstream() async throws {
        let (port, log, _) = try await startRelay(targets: [])
        let cases: [(String, Int)] = [
            ("[::ffff:127.0.0.1%.quickconnect.to]:443", 400),
            ("nas%25en0.quickconnect.to:443", 403),
            ("127.0.0.1:\(echo.port)", 403),
            ("10-0-0-10.abc.direct.quickconnect.to:443", 403),
        ]
        for (authority, expected) in cases {
            let client = try await connect(port)
            await client.send(connectRequest(authority))

            let reply = await client.readResponse()

            XCTAssertEqual(reply?.status, expected, authority)
            client.close()
        }
        XCTAssertEqual(echo.accepted, 0)
        XCTAssertFalse(log.lines.contains { $0.contains("allowed") || $0.contains("upstream failed") }, "\(log.lines)")
        XCTAssertFalse(log.lines.contains { $0.contains("quickconnect") }, "\(log.lines)")
    }

    // MARK: "Unreachable upstream gets 502"

    func testUnreachableUpstreamGets502() async throws {
        let closed = try await unusedPort()
        let (port, log, _) = try await startRelay(
            targets: [RelayTarget(host: "127.0.0.1", port: closed)],
            limits: RelayLimits(upstreamSeconds: 1)
        )
        let client = try await connect(port)
        let started = Date()

        await client.send(connectRequest("127.0.0.1:\(closed)"))
        let reply = await client.readResponse()
        let elapsed = Date().timeIntervalSince(started)
        let ended = await client.readsEOF()

        XCTAssertEqual(reply?.status, 502)
        XCTAssertLessThan(elapsed, 2)
        XCTAssertTrue(ended)
        XCTAssertTrue(log.lines.contains { $0.hasSuffix("upstream failed status=502") }, "\(log.lines)")
        client.close()
    }

    // MARK: "Close on one side ends the tunnel"

    private func openTunnel(_ port: UInt16) async throws -> LoopbackClient {
        let client = try await connect(port)
        await client.send(connectRequest("127.0.0.1:\(echo.port)"))
        let reply = await client.readResponse()
        XCTAssertEqual(reply?.status, 200)
        await client.send("ping")
        let pong = await client.read(count: 4)
        XCTAssertEqual(pong, Data("ping".utf8))
        return client
    }

    func testServerCloseReachesTheClient() async throws {
        let (port, log, _) = try await startRelay(targets: [echoTarget])
        let client = try await openTunnel(port)

        echo.closeConnections()
        let ended = await client.readsEOF()
        client.close()
        let closedLogged = await eventually { log.lines.contains { $0.contains(" closed up=") } }
        try await Task.sleep(for: .milliseconds(200))

        XCTAssertTrue(ended)
        XCTAssertTrue(closedLogged)
        XCTAssertEqual(log.lines.filter { $0.contains(" closed up=") }.count, 1)
    }

    func testClientCloseReachesTheServer() async throws {
        let (port, log, _) = try await startRelay(targets: [echoTarget])
        let client = try await openTunnel(port)

        client.close()
        let serverSawEOF = await eventually { self.echo.sawEOF }
        let closedLogged = await eventually { log.lines.contains { $0.contains(" closed up=") } }
        try await Task.sleep(for: .milliseconds(200))

        XCTAssertTrue(serverSawEOF)
        XCTAssertTrue(closedLogged)
        XCTAssertEqual(log.lines.filter { $0.contains(" closed up=") }.count, 1)
    }

    // MARK: "Relay file has port token and mode 0600"

    func testRelayFileHoldsPortAndTokenWithMode0600() async throws {
        let (port, _, _) = try await startRelay(targets: [])

        let data = try Data(contentsOf: relayFile)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let mode = try FileManager.default.attributesOfItem(atPath: relayFile.path)[.posixPermissions] as? Int
        let names = try FileManager.default.contentsOfDirectory(atPath: folder.path)

        XCTAssertEqual(json["port"] as? Int, Int(port))
        XCTAssertEqual(json["token"] as? String, Self.tokenHex)
        XCTAssertEqual(mode, 0o600)
        XCTAssertEqual(names, ["relay.json"])
    }

    func testEachStartHasANewSystemToken() async throws {
        _ = try await startRelay(targets: [], random: SystemRandom())
        let first = RelayFile.token(at: relayFile)
        relay?.stop()

        _ = try await startRelay(targets: [], random: SystemRandom())
        let second = RelayFile.token(at: relayFile)

        XCTAssertEqual(first?.count, 64)
        XCTAssertEqual(second?.count, 64)
        XCTAssertNotEqual(first, second)
    }

    // MARK: "Stop removes only its own relay file"

    func testStopDeletesTheFileAndClosesThePort() async throws {
        let (port, _, _) = try await startRelay(targets: [])

        relay?.stop()
        let refused = await LoopbackClient.isRefused(port: port)

        XCTAssertFalse(FileManager.default.fileExists(atPath: relayFile.path))
        XCTAssertTrue(refused)
    }

    func testStopKeepsAFileWrittenByAnotherInstance() async throws {
        _ = try await startRelay(targets: [])
        let other = #"{"port": 41000, "token": "\#(String(repeating: "ee", count: 32))"}"#
        try Data(other.utf8).write(to: relayFile)

        relay?.stop()

        XCTAssertEqual(try String(contentsOf: relayFile, encoding: .utf8), other)
    }

    func testSecondStartIsRefused() async throws {
        let (port, _, _) = try await startRelay(targets: [])
        let fileBefore = try String(contentsOf: relayFile, encoding: .utf8)

        do {
            _ = try await relay?.start(targets: FixedTargets([]))
            XCTFail("a second start must fail")
        } catch {
            XCTAssertEqual(error as? RelayFailure, .alreadyStarted)
        }

        XCTAssertEqual(try String(contentsOf: relayFile, encoding: .utf8), fileBefore)
        let client = await LoopbackClient.connect(port: port)
        XCTAssertNotNil(client, "the first listener keeps running")
        client?.close()
    }

    func testStopWhileWaitingForTheAllowListOpensNoUpstream() async throws {
        let gate = StopSignal()
        let source = GatedTargets([echoTarget], gate: gate)
        let relay = RelayServer(file: relayFile, random: FixedRandom(bytes: Self.tokenBytes), log: LineLog())
        self.relay = relay
        let port = try await relay.start(targets: source)
        let client = try await connect(port)

        await client.send(connectRequest("127.0.0.1:\(echo.port)"))
        let waiting = await eventually { source.calls == 1 }
        relay.stop()
        gate.fire()
        try await Task.sleep(for: .milliseconds(300))

        XCTAssertTrue(waiting)
        XCTAssertEqual(echo.accepted, 0)
        client.close()
    }

    // MARK: "Failed start leaves no listener"

    func testUnwritableFolderFailsAndClosesTheListener() async throws {
        let port = try await unusedPort()
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: folder.path)
        let relay = RelayServer(file: relayFile, random: FixedRandom(bytes: Self.tokenBytes), log: LineLog(), limits: RelayLimits(port: port))
        self.relay = relay

        do {
            _ = try await relay.start(targets: FixedTargets([]))
            XCTFail("start must fail")
        } catch {}
        let refused = await LoopbackClient.isRefused(port: port)

        XCTAssertFalse(FileManager.default.fileExists(atPath: relayFile.path))
        XCTAssertTrue(refused, "the listener must be closed")
    }

    func testPortInUseFailsAndKeepsTheExistingFile() async throws {
        let existing = #"{"port": 41000, "token": "\#(String(repeating: "ee", count: 32))"}"#
        try Data(existing.utf8).write(to: relayFile)
        let occupied = try await EchoServer.start()
        defer { occupied.stop() }
        let relay = RelayServer(file: relayFile, random: FixedRandom(bytes: Self.tokenBytes), log: LineLog(), limits: RelayLimits(port: occupied.port))
        self.relay = relay

        do {
            _ = try await relay.start(targets: FixedTargets([]))
            XCTFail("start must fail")
        } catch {}

        XCTAssertEqual(try String(contentsOf: relayFile, encoding: .utf8), existing)
    }

    /// A port nothing listens on: the echo server's own listener is not reused.
    private func unusedPort() async throws -> UInt16 {
        let server = try await EchoServer.start()
        let port = server.port
        server.stop()
        _ = await LoopbackClient.isRefused(port: port)
        return port
    }
}

struct FixedRandom: RandomSource {
    let bytes: [UInt8]

    func bytes(_ count: Int) -> [UInt8] {
        Array(bytes.prefix(count))
    }
}

/// Answers a fixed allow-list and counts the questions.
final class FixedTargets: RelayTargetSource, @unchecked Sendable {
    private let targets: [RelayTarget]
    private let lock = NSLock()
    private var count = 0

    init(_ targets: [RelayTarget]) {
        self.targets = targets
    }

    var calls: Int {
        lock.withLock { count }
    }

    func relayTargets() async -> [RelayTarget] {
        lock.withLock { count += 1 }
        return targets
    }
}

/// Answers only after `gate` fires.
final class GatedTargets: RelayTargetSource, @unchecked Sendable {
    private let targets: [RelayTarget]
    private let gate: StopSignal
    private let lock = NSLock()
    private var count = 0

    init(_ targets: [RelayTarget], gate: StopSignal) {
        self.targets = targets
        self.gate = gate
    }

    var calls: Int {
        lock.withLock { count }
    }

    func relayTargets() async -> [RelayTarget] {
        lock.withLock { count += 1 }
        await gate.wait()
        return targets
    }
}

/// A thread-safe `HostLogging` that keeps every line.
final class LineLog: HostLogging, @unchecked Sendable {
    private let lock = NSLock()
    private var all: [String] = []

    var lines: [String] {
        lock.lock()
        defer { lock.unlock() }
        return all
    }

    func info(_ message: String) { append(message) }
    func warn(_ message: String) { append(message) }

    private func append(_ line: String) {
        lock.lock()
        all.append(line)
        lock.unlock()
    }
}
