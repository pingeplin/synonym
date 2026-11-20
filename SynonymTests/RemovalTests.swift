import Shared
import XCTest

@MainActor
final class RemovalTests: XCTestCase {
    private func registrar(_ h: Harness) -> DomainRegistrar {
        DomainRegistrar(domains: h.domains, probe: h.probe, sleeper: h.clock, log: h.hostLog)
    }

    private func remove(_ h: Harness, until seconds: Double) async -> DomainRegistrar.RemoveOutcome? {
        var outcome: DomainRegistrar.RemoveOutcome?
        let registrar = registrar(h)
        h.launch { outcome = await registrar.remove(Identifiers.domainID, displayName: Identifiers.domainDisplayName) }
        await h.clock.advance(to: seconds)
        return outcome
    }

    func testH7SignOutOrder() async {
        let h = Harness()
        await h.signedIn()

        await h.controller.signOut()
        await h.clock.advance(to: 120)

        XCTAssertTrue(h.log.contains(inOrder: [
            "shutdown", "userVisibleURL", "remove(synonym)", "domainIDs", "exists",
            "deleteSecrets", "deleteStoreFiles", "clearConfig", "clearPendingAttention",
        ]))
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertNil(h.accounts.config)
        XCTAssertTrue(h.accounts.secrets.isEmpty)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    func testH7SignOutWaitsForTheRunningPoll() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollDuration = 10
        await h.clock.advance(to: 30)

        h.launch { await h.controller.signOut() }
        await h.clock.advance(to: 60)

        XCTAssertEqual(h.core.pollEnds.last, 40)
        XCTAssertEqual(h.log.times("shutdown"), [40])
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testH12StuckRemovalIsRecoveredByAddingAndRemovingAgain() async {
        let h = Harness()
        h.domains.ids = [Identifiers.domainID]
        h.domains.stuckForRecoveries = 1

        let outcome = await remove(h, until: 200)

        XCTAssertEqual(outcome, .removed(RemoveReport(recoveries: 1, waited: 120)))
        let calls = h.log.names.filter { ["userVisibleURL", "remove(synonym)", "add(synonym,\(Identifiers.domainDisplayName))"].contains($0) }
        XCTAssertEqual(calls, ["userVisibleURL", "remove(synonym)", "add(synonym,\(Identifiers.domainDisplayName))", "remove(synonym)"])
        XCTAssertEqual(h.log.times("add(synonym,\(Identifiers.domainDisplayName))"), [120])
    }

    func testH13RemovalGivesUpAfterTwoRecoveries() async {
        let h = Harness()
        h.domains.ids = [Identifiers.domainID]
        h.domains.stuckForRecoveries = .max

        let outcome = await remove(h, until: 500)

        XCTAssertEqual(outcome, .failed(DomainRegistrar.RemoveFailure(recoveries: 2, waited: 360, listed: true, folder: false)))
        XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 2)
    }

    func testH13FailedRemovalStillDeletesTheAccountAndRetryOnlyRemoves() async {
        let h = Harness()
        await h.signedIn()
        h.domains.stuckForRecoveries = .max

        h.launch { await h.controller.signOut() }
        await h.clock.advance(to: 500)
        let failed = h.controller.state
        let deletes = (h.log.count("deleteSecrets"), h.log.count("deleteStoreFiles"), h.log.count("clearConfig"))
        h.domains.stuckForRecoveries = 0
        await h.controller.retryRemoval()

        XCTAssertEqual(failed, .error(.removeFailed(recoveries: 2, waited: 360)))
        XCTAssertEqual(deletes.0, 1)
        XCTAssertEqual(deletes.1, 1)
        XCTAssertEqual(deletes.2, 1)
        XCTAssertNil(h.accounts.config)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.log.count("shutdown"), 1)
        XCTAssertEqual(h.log.count("deleteSecrets"), 1)
        XCTAssertEqual(h.log.count("deleteStoreFiles"), 1)
    }

    func testH14FolderMustBeGoneToo() async {
        let h = Harness()
        h.domains.ids = [Identifiers.domainID]
        h.probe.existsUntil = 10

        let outcome = await remove(h, until: 60)

        XCTAssertEqual(outcome, .removed(RemoveReport(recoveries: 0, waited: 10)))
        XCTAssertEqual(h.log.times("exists").prefix(3), [0, 5, 10])
    }

    func testH14FolderThatStaysTriggersRecovery() async {
        let h = Harness()
        h.domains.ids = [Identifiers.domainID]
        h.probe.existsUntil = .infinity

        let outcome = await remove(h, until: 500)

        XCTAssertEqual(outcome, .failed(DomainRegistrar.RemoveFailure(recoveries: 2, waited: 360, listed: false, folder: true)))
        XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 2)
    }

    func testRemovalWithoutAFolderURLChecksOnlyTheDomainList() async {
        let h = Harness()
        h.domains.ids = [Identifiers.domainID]
        h.domains.urlFails = true
        h.probe.existsUntil = .infinity

        let outcome = await remove(h, until: 10)

        XCTAssertEqual(outcome, .removed(RemoveReport(recoveries: 0, waited: 0)))
        XCTAssertEqual(h.log.count("exists"), 0)
    }
}
