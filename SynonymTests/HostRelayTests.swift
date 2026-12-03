import Shared
import XCTest

/// Spec 2611.0008: the HostController part of "Failed start leaves no listener", and the
/// scenarios from "Relay follows the HostApp lifecycle" to "Serve mode failure is reported":
/// the relay's lifecycle and allow-list in the HostApp, the IPv6 check, the extension's diagnosis and `--serve`.
@MainActor
final class HostRelayTests: XCTestCase {
    private var container: URL!

    override func setUpWithError() throws {
        container = FileManager.default.temporaryDirectory.appendingPathComponent("synonym-relay-cli-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: container)
    }

    private var resultFile: URL { container.appendingPathComponent("cli-result.txt") }
    private var serveLogFile: URL { container.appendingPathComponent("serve-log.txt") }
    private var credentialsFile: URL { container.appendingPathComponent("dev-credentials.env") }

    private var result: String? {
        try? String(contentsOf: resultFile, encoding: .utf8)
    }

    private func runner(_ h: Harness, waitForStop: @escaping @Sendable () async -> Void = { XCTFail("only --serve waits") }) -> HostCommandRunner {
        HostCommandRunner(deps: h.deps, files: GroupFiles(container: container), waitForStop: waitForStop)
    }

    private func writeCredentials(baseURL: String) throws {
        let text = """
        HM_TEST_ACCOUNT=tester
        HM_TEST_PASSWORD=pw
        HM_TEST_BASE_URL=\(baseURL)
        HM_TEST_CERT_SHA256=\(String(repeating: "ab", count: 32))
        """
        try Data(text.utf8).write(to: credentialsFile)
    }

    private let x = RelayTarget(host: "nas.example", port: 5001)
    private let y = RelayTarget(host: "10.0.0.10", port: 5443)

    // MARK: "Relay follows the HostApp lifecycle"

    func testInteractiveStartStartsTheRelayBeforeAddAndPoll() async {
        let h = Harness()
        h.storeAccount(domain: false)

        h.controller.start()
        await h.clock.advance(to: 30)

        XCTAssertEqual(h.log.count("relay.start"), 1)
        let start = h.log.index(of: "relay.start") ?? .max
        XCTAssertLessThan(start, h.log.index(of: FakeDomains.addCall) ?? -1)
        XCTAssertLessThan(start, h.log.index(of: "pollOnce") ?? -1)
        XCTAssertTrue(h.relay.sources.first === h.controller)
    }

    func testWillTerminateStopsTheRelay() async {
        let h = Harness()
        h.storeAccount()
        h.controller.start()
        await h.clock.settle()

        h.controller.willTerminate()

        XCTAssertEqual(h.relay.stops, 1)
    }

    func testCommandLineActionsNeverStartTheRelay() async throws {
        for argument in ["--poll", "--status", "--domain-path", "--remove-domain", "--sign-out", "--dev-sign-in"] {
            let h = Harness(mode: .commandLine)
            h.storeAccount()
            try? FileManager.default.removeItem(at: resultFile)
            try writeCredentials(baseURL: "https://nas.example:8443")
            let command = try XCTUnwrap(HostCommand(arguments: [argument]))

            h.launch { _ = await self.runner(h).run(command) }
            await h.clock.advance(to: 500)

            XCTAssertNotNil(result, argument)
            XCTAssertEqual(h.log.count("relay.start"), 0, argument)
        }
    }

    // MARK: "Failed start leaves no listener" (HostController)

    func testRelayFailureIsLoggedAndStartUpContinues() async {
        let h = Harness()
        h.storeAccount()
        h.relay.startError = RelayFailure.listenFailed

        h.controller.start()
        await h.clock.advance(to: 30)

        XCTAssertTrue(h.hostLog.warnings.contains { $0.contains("relay unavailable") }, "\(h.hostLog.warnings)")
        XCTAssertTrue(h.states.contains(.registering))
        XCTAssertNotNil(h.running, "start-up reaches running without the relay")
    }

    // MARK: "Allow list comes from the current core"

    func testAllowListComesFromTheCurrentCore() async {
        let h = Harness()
        let renewed = h.another()
        h.core.relayTargetList = [x]
        renewed.relayTargetList = [y]
        h.factory.cores = [h.core, renewed]
        let signedOut = await h.controller.relayTargets()
        await h.signedIn(form: SignInForm(target: .address("nas.local"), account: "tester", password: "pw"))
        let signedIn = await h.controller.relayTargets()
        h.accounts.pendingAttention = .certificateChanged(expected: Harness.sha, actual: Harness.otherSha)
        await h.clock.advance(to: 30)

        await h.controller.trustCertificate()
        let trusted = await h.controller.relayTargets()

        XCTAssertEqual(signedOut, [])
        XCTAssertEqual(signedIn, [x])
        XCTAssertEqual(trusted, [y])
        XCTAssertEqual(h.factory.configs.count, 2)
        XCTAssertTrue(h.factory.configs.allSatisfy { $0.relayFile == nil })
    }

    func testStoredAccountCoreHasNoRelayFile() async {
        let h = Harness()
        h.storeAccount()
        h.core.relayTargetList = [x]

        h.controller.start()
        await h.clock.settle()
        let targets = await h.controller.relayTargets()

        XCTAssertEqual(targets, [x])
        XCTAssertFalse(h.factory.configs.isEmpty)
        XCTAssertTrue(h.factory.configs.allSatisfy { $0.relayFile == nil })
    }

    // MARK: "IPv6 literal address is rejected"

    private static let ipv6Message = "不支援 IPv6 位址，請改用主機名稱或 IPv4 位址"
    private static let formatMessage = "位址的格式是 host 或 host:port（port 1–65535）"

    func testIPv6AddressesAreRefusedBeforeAnyCore() async {
        for address in ["fe80::1", "[fe80::1]:5001", "::1", "[::1]"] {
            let h = Harness()

            await h.controller.signIn(SignInForm(target: .address(address), account: "tester", password: "pw"))

            XCTAssertEqual(h.controller.fieldErrors[.target], Self.ipv6Message, address)
            XCTAssertEqual(h.log.count("make"), 0, address)
            XCTAssertEqual(h.log.count("signIn"), 0, address)
        }
        XCTAssertNotEqual(Self.ipv6Message, Self.formatMessage)
    }

    func testHostNamesAndIPv4StillPass() {
        for address in ["nas.local:8443", "192.168.1.2"] {
            let form = SignInForm(target: .address(address), account: "tester", password: "pw")

            let result = HostController.validate(form, relayChoice: .ask)

            XCTAssertNotNil(try? result.get(), address)
        }
    }

    func testDevSignInRefusesAnIPv6BaseURL() async throws {
        let h = Harness(mode: .commandLine)
        try writeCredentials(baseURL: "https://[fe80::1]:8443")

        let line = await runner(h).run(.devSignIn)

        XCTAssertEqual(line, "ERROR dev-sign-in ipv6Unsupported")
        XCTAssertEqual(result, line)
        XCTAssertFalse(FileManager.default.fileExists(atPath: credentialsFile.path))
        XCTAssertEqual(h.log.count("make"), 0)
    }

    // MARK: "Unreachable diagnosis picks the right hint"

    func testDiagnosisPlan() {
        let unreachable = CoreError.ServerUnreachable(detail: "no reachable candidate (1 attempts)")
        let direct = ConnectTarget.direct(host: "nas", port: 5001, trustedSha256: nil)

        XCTAssertEqual(UnreachableDiagnosis.plan(for: unreachable, target: direct, usesRelay: true), .viaRelay)
        XCTAssertEqual(UnreachableDiagnosis.plan(for: unreachable, target: direct, usesRelay: false), .checkLocalNetwork(host: "nas", port: 5001))
        XCTAssertEqual(UnreachableDiagnosis.plan(for: unreachable, target: .quickConnect(id: "qc"), usesRelay: false), UnreachableDiagnosis.none)
        XCTAssertEqual(UnreachableDiagnosis.plan(for: CoreError.NotFound, target: direct, usesRelay: false), UnreachableDiagnosis.none)
        XCTAssertEqual(UnreachableDiagnosis.plan(for: unreachable, target: nil, usesRelay: false), UnreachableDiagnosis.none)
    }

    // MARK: "Serve mode runs the relay"

    func testServeRunsTheRelayUntilStopped() async throws {
        let h = Harness(mode: .commandLine)
        h.storeAccount()
        h.core.relayTargetList = [x]
        try Data("old line\n".utf8).write(to: serveLogFile)
        var logExistedDuringStart: Bool?
        var resultDuringStart: String?
        h.relay.duringStart = { [self] in
            logExistedDuringStart = FileManager.default.fileExists(atPath: serveLogFile.path)
            resultDuringStart = result
        }
        let stop = StopSignal()
        let runner = runner(h) { await stop.wait() }

        let task = Task { await runner.run(.serve) }
        let ready = await eventually { self.result == "OK serve pid=\(getpid())" }
        let source = try XCTUnwrap(h.relay.sources.first)
        let targets = await source.relayTargets()
        try Data("OK poll journal_added=0".utf8).write(to: resultFile)
        stop.fire()
        _ = await task.value

        XCTAssertTrue(ready)
        XCTAssertEqual(h.log.count("relay.start"), 1)
        XCTAssertEqual(targets, [x])
        XCTAssertEqual(logExistedDuringStart, false)
        XCTAssertFalse(resultDuringStart?.hasPrefix("OK serve") ?? false)
        XCTAssertEqual(h.relay.stops, 1)
        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertEqual(result, "OK poll journal_added=0")
        for call in [FakeDomains.addCall, "remove(synonym)", "pollOnce", "signalWorkingSet(synonym)"] {
            XCTAssertEqual(h.log.count(call), 0, call)
        }
    }

    func testServeArgument() {
        XCTAssertEqual(HostCommand(arguments: ["--serve"]), .serve)
    }

    func testServeLogWritesToBothInOrder() throws {
        let base = FakeHostLog()
        let file = container.appendingPathComponent("serve-log.txt")
        try Data("earlier\n".utf8).write(to: file)
        let log = ServeLog(base: base, file: file)

        log.info("a")
        log.warn("b")

        XCTAssertEqual(base.infos, ["a"])
        XCTAssertEqual(base.warnings, ["b"])
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "earlier\na\nb\n")
    }

    func testServeLogCreatesTheFile() throws {
        let file = container.appendingPathComponent("serve-log.txt")
        let log = ServeLog(base: FakeHostLog(), file: file)

        log.info("a")
        log.info("b")

        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "a\nb\n")
    }

    // MARK: "Serve mode failure is reported"

    func testServeWithoutAnAccount() async {
        let h = Harness(mode: .commandLine)

        let line = await runner(h).run(.serve)

        XCTAssertEqual(line, "ERROR serve NotAuthenticated")
        XCTAssertEqual(result, line)
        XCTAssertEqual(h.log.count("relay.start"), 0)
    }

    func testServeWhenTheRelayFails() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount()
        h.relay.startError = RelayFailure.listenFailed
        let stop = StopSignal()

        let line = await runner(h) { await stop.wait() }.run(.serve)

        XCTAssertEqual(line, "ERROR serve relayFailed")
        XCTAssertEqual(result, line)
        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertFalse(stop.waited)
    }
}

/// An injectable `waitForStop`.
final class StopSignal: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Void, Never>?
    private var fired = false
    private(set) var waited = false

    func wait() async {
        await withCheckedContinuation { continuation in
            let resumeNow = lock.withLock {
                waited = true
                if fired {
                    return true
                }
                self.continuation = continuation
                return false
            }
            if resumeNow {
                continuation.resume()
            }
        }
    }

    func fire() {
        let pending = lock.withLock {
            fired = true
            defer { continuation = nil }
            return continuation
        }
        pending?.resume()
    }
}
