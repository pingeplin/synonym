import Shared
import XCTest

@MainActor
final class CommandTests: XCTestCase {
    private var container: URL!

    override func setUpWithError() throws {
        container = FileManager.default.temporaryDirectory.appendingPathComponent("synonym-cli-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: container)
    }

    private var credentialsFile: URL {
        container.appendingPathComponent("dev-credentials.env")
    }

    private func writeCredentials(sha: String) throws {
        let text = """
        HM_TEST_ACCOUNT=tester
        HM_TEST_PASSWORD=pw-SENTINEL
        HM_TEST_BASE_URL=https://nas.example:8443
        HM_TEST_CERT_SHA256=\(sha)
        """
        try Data(text.utf8).write(to: credentialsFile)
    }

    private func run(_ h: Harness, _ arguments: [String]) async -> String {
        guard let command = HostCommand(arguments: arguments) else {
            XCTFail("no command for \(arguments)")
            return ""
        }
        await HostCommandRunner(deps: h.deps, files: GroupFiles(container: container), waitForStop: { XCTFail("only --serve waits") }).run(command)
        return (try? String(contentsOf: container.appendingPathComponent("cli-result.txt"), encoding: .utf8)) ?? ""
    }

    private static let upperColonSha = (0..<32).map { _ in "AB" }.joined(separator: ":")

    func testH35DevSignInUsesTheFileAndDeletesIt() async throws {
        let h = Harness(mode: .commandLine)
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(h.factory.configs.first?.target, .direct(host: "nas.example", port: 8443, trustedSha256: String(repeating: "ab", count: 32)))
        XCTAssertFalse(FileManager.default.fileExists(atPath: credentialsFile.path))
        XCTAssertEqual(result, "OK dev-sign-in retries=0 waited=0")
        XCTAssertFalse(result.contains("SENTINEL"))
    }

    func testH35DevSignInReportsTheCoreError() async throws {
        let h = Harness(mode: .commandLine)
        h.core.signInResults = [.failure(CoreError.NotAuthenticated)]
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertFalse(FileManager.default.fileExists(atPath: credentialsFile.path))
        XCTAssertEqual(result, "ERROR dev-sign-in NotAuthenticated")
    }

    func testH35DevSignInReportsADisabledDomainWithoutWaiting() async throws {
        let h = Harness(mode: .commandLine)
        h.domains.enabled = false
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in user-disabled")
        XCTAssertEqual(h.clock.seconds, 0)
    }

    func testH35DevSignInWithoutTheFile() async {
        let h = Harness(mode: .commandLine)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in missingCredentials")
        XCTAssertEqual(h.log.count("make"), 0)
    }

    func testH35DevSignInRejectsAShortFingerprint() async throws {
        let h = Harness(mode: .commandLine)
        try writeCredentials(sha: String(repeating: "a", count: 62))

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in invalidCredentials")
        XCTAssertFalse(FileManager.default.fileExists(atPath: credentialsFile.path))
        XCTAssertEqual(h.log.count("make"), 0)
    }

    func testH36DomainPath() async {
        let registered = Harness(mode: .commandLine)
        registered.domains.ids = [Identifiers.domainID]
        let missing = Harness(mode: .commandLine)

        let found = await run(registered, ["--domain-path"])
        let notFound = await run(missing, ["--domain-path"])

        XCTAssertEqual(found, "OK domain-path \(registered.domains.url.path)")
        XCTAssertEqual(notFound, "ERROR domain-path notRegistered")
    }

    func testH36RemoveDomainReportsRecoveries() async {
        let h = Harness(mode: .commandLine)
        h.domains.ids = [Identifiers.domainID]
        h.domains.stuckForRecoveries = 1
        var result = ""

        h.launch { result = await self.run(h, ["--remove-domain"]) }
        await h.clock.advance(to: 200)

        XCTAssertEqual(result, "OK remove-domain recoveries=1 waited=120")
    }

    func testH36PollSignalsNewChanges() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount()
        h.core.pollResults = [.success(summary(journalAdded: 2))]

        let result = await run(h, ["--poll"])

        XCTAssertEqual(result, "OK poll journal_added=2")
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)"), 1)
        XCTAssertEqual(h.core.shutdowns, 1)
    }

    func testH36PollWithoutAnAccount() async {
        let h = Harness(mode: .commandLine)

        let result = await run(h, ["--poll"])

        XCTAssertEqual(result, "ERROR poll NotAuthenticated")
    }

    func testH36UnknownAction() async {
        let h = Harness(mode: .commandLine)

        let result = await run(h, ["--bogus"])

        XCTAssertEqual(result, "ERROR bogus unrecognized")
        XCTAssertNil(HostCommand(arguments: []))
    }

    func testH36Status() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount()

        let result = await run(h, ["--status"])

        XCTAssertEqual(result, "OK status account=present domain=present userEnabled=true")
    }

    func testH36SignOutRemovesTheKeychainItem() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount()

        let result = await run(h, ["--sign-out"])

        XCTAssertEqual(result, "OK sign-out keychain=absent")
        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertNil(h.accounts.config)
    }

    func testH36NoActionRunsTheStartUpSteps() async {
        for arguments in [["--poll"], ["--domain-path"], ["--status"], ["--bogus"]] {
            let h = Harness(mode: .commandLine)
            h.storeAccount()
            h.domains.ids = [Identifiers.spikeDomainID, Identifiers.domainID]

            _ = await run(h, arguments)

            XCTAssertEqual(h.log.count("remove(spike)"), 0, "\(arguments)")
            XCTAssertEqual(h.log.count("deleteSpikeKeychainItem"), 0, "\(arguments)")
            XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 0, "\(arguments)")
        }
    }

    func testStatusWithoutADomain() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount(domain: false)

        let result = await run(h, ["--status"])

        XCTAssertEqual(result, "OK status account=present domain=absent userEnabled=unknown")
    }

    func testSignOutWithoutAnAccountSkipsShutdown() async {
        let h = Harness(mode: .commandLine)

        let result = await run(h, ["--sign-out"])

        XCTAssertEqual(result, "OK sign-out keychain=absent")
        XCTAssertEqual(h.core.shutdowns, 0)
        XCTAssertEqual(h.log.count("make"), 0)
    }

    func testSignOutReportsAFailedRemoval() async {
        let h = Harness(mode: .commandLine)
        h.storeAccount()
        h.domains.stuckForRecoveries = .max
        var result = ""

        h.launch { result = await self.run(h, ["--sign-out"]) }
        await h.clock.advance(to: 500)

        XCTAssertEqual(result, "ERROR sign-out removeFailed recoveries=2 waited=360 listed=true folder=false")
        XCTAssertNil(h.accounts.config)
    }

    func testDevSignInRunsInCommandLineMode() async throws {
        let h = Harness(mode: .interactive)
        try writeCredentials(sha: Self.upperColonSha)

        _ = await run(h, ["--dev-sign-in"])
        h.network.send(true)
        await h.clock.advance(to: 60)

        XCTAssertEqual(h.log.count("loginItem.register"), 0)
        XCTAssertEqual(h.log.count("networkChanged"), 0)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    func testDevSignInReportsALocalNetworkDenial() async throws {
        let h = Harness(mode: .commandLine)
        h.core.signInResults = [.failure(CoreError.ServerUnreachable(detail: "no reachable candidate (1 attempts)"))]
        h.localNetwork.denied = true
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in LocalNetworkDenied")
        XCTAssertEqual(h.localNetwork.checks, ["nas.example:8443"])
    }

    func testDevSignInKeepsServerUnreachableWithoutADenial() async throws {
        let h = Harness(mode: .commandLine)
        h.core.signInResults = [.failure(CoreError.ServerUnreachable(detail: "no reachable candidate (1 attempts)"))]
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in ServerUnreachable")
    }

    func testDevSignInChecksTheLocalNetworkOnlyForUnreachableServers() async throws {
        let h = Harness(mode: .commandLine)
        h.core.signInResults = [.failure(CoreError.NotAuthenticated)]
        h.localNetwork.denied = true
        try writeCredentials(sha: Self.upperColonSha)

        let result = await run(h, ["--dev-sign-in"])

        XCTAssertEqual(result, "ERROR dev-sign-in NotAuthenticated")
        XCTAssertTrue(h.localNetwork.checks.isEmpty)
    }
}
