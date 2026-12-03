import FileProvider
import Shared
import XCTest

/// 「暫停同步」 and 「繼續同步」 (spec 2611.0007, "Pause disconnects the domain and stops polling" to
/// "File provider operations run one at a time").
@MainActor
final class SyncPauseTests: XCTestCase {
    private let add = FakeDomains.addCall
    private let disconnect = "disconnect(synonym,同步已暫停)"
    private let reconnect = "reconnect(synonym)"
    private let failure = NSFileProviderError(.noSuchItem)

    private func signals(_ h: Harness) -> [String] {
        h.log.names.filter { $0.hasPrefix("signalErrorResolved") }
    }

    /// Signed in at second 0, paused at second 10.
    private func paused() async -> Harness {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 10)
        await h.controller.pauseSync()
        return h
    }

    private func assertChoiceMatchesState(_ h: Harness, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(h.accounts.config?.syncPaused, h.controller.state == .paused, file: file, line: line)
    }

    // MARK: "Pause disconnects the domain and stops polling"

    func testPauseStoresTheChoiceThenDisconnectsAndNothingPolls() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 10)
        let before = h.log.names.count

        await h.controller.pauseSync()
        await h.clock.advance(to: 200)
        h.controller.syncNow()
        await h.clock.settle()

        XCTAssertEqual(Array(h.log.names[before...]), ["saveConfig", disconnect])
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertEqual(h.accounts.config?.syncPaused, true)
        XCTAssertTrue(h.domains.disconnected)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    func testTheStateIsPausedBeforeTheDisconnectEnds() async {
        let h = Harness()
        await h.signedIn()
        h.domains.operationDuration = 10
        await h.clock.advance(to: 10)

        h.launch { await h.controller.pauseSync() }
        await h.clock.advance(to: 15)
        let during = (h.controller.state, h.domains.disconnected)
        await h.clock.advance(to: 20)

        XCTAssertEqual(during.0, .paused)
        XCTAssertFalse(during.1)
        XCTAssertTrue(h.domains.disconnected)
        XCTAssertEqual(h.controller.state, .paused)
    }

    func testUnreachableAndOfflineCanPause() async {
        let unreachable = Harness()
        await ScreenState.unreachable.arrange(unreachable)
        let offline = Harness()
        await ScreenState.offline.arrange(offline)

        for (h, from) in [(unreachable, HostState.error(.unreachable)), (offline, .offline)] {
            XCTAssertEqual(h.controller.state, from)
            await h.controller.pauseSync()

            XCTAssertEqual(h.controller.state, .paused, "\(from)")
            XCTAssertEqual(h.log.count(disconnect), 1, "\(from)")
            XCTAssertEqual(h.accounts.config?.syncPaused, true, "\(from)")
        }
    }

    func testOtherStatesCannotPause() async {
        let arrangements: [ScreenState] = [
            .signedOut, .needsSignIn, .registering, .needsEnable, .needsRelayConsent, .needsCertificateTrust,
            .registerFailed, .paused,
        ]
        for arrangement in arrangements {
            let h = Harness()
            await arrangement.arrange(h)
            let state = h.controller.state
            let calls = (h.log.count("saveConfig"), h.log.count(disconnect))

            await h.controller.pauseSync()

            XCTAssertEqual(h.controller.state, state, arrangement.name)
            XCTAssertEqual(h.log.count("saveConfig"), calls.0, arrangement.name)
            XCTAssertEqual(h.log.count(disconnect), calls.1, arrangement.name)
        }
    }

    func testThePollThatStillRunsIsIgnored() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollDuration = 20
        await h.clock.advance(to: 35)

        await h.controller.pauseSync()
        await h.clock.advance(to: 120)

        XCTAssertEqual(h.core.pollStarts, [0, 30])
        XCTAssertEqual(h.core.pollEnds, [0, 50])
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertEqual(h.states.last, .paused)
    }

    func testASecondPressWhileTheFirstRunsDoesNothing() async {
        let h = Harness()
        await h.signedIn()
        h.domains.operationDuration = 10
        await h.clock.advance(to: 10)

        h.launch { await h.controller.pauseSync() }
        await h.clock.advance(to: 12)
        h.launch { await h.controller.resumeSync() }
        await h.clock.advance(to: 45)

        XCTAssertEqual(h.log.count(reconnect), 0)
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertEqual(h.accounts.config?.syncPaused, true)
    }

    // MARK: "Resume reconnects and polls at once"

    func testResumeClearsTheChoiceReconnectsSignalsAndPollsAtOnce() async {
        let h = await paused()
        await h.clock.advance(to: 100)
        let before = h.log.names.count

        await h.controller.resumeSync()
        await h.clock.advance(to: 135)

        XCTAssertEqual(
            Array(h.log.names[before...].prefix(4)),
            ["saveConfig", reconnect, "signalErrorResolved(synonym,cannotSynchronize)", "pollOnce"]
        )
        XCTAssertEqual(h.core.pollStarts, [0, 100, 130])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(130)))
        XCTAssertEqual(h.accounts.config?.syncPaused, false)
        XCTAssertFalse(h.domains.disconnected)
        XCTAssertEqual(signals(h), ["signalErrorResolved(synonym,cannotSynchronize)"])
    }

    func testResumeWithoutNetworkGoesOfflineUntilTheNetworkReturns() async {
        let h = await paused()
        h.network.send(false)
        await h.clock.settle()
        let whilePaused = h.controller.state

        await h.controller.resumeSync()
        let resumed = (h.controller.state, h.core.pollStarts, signals(h))
        h.network.send(true)
        await h.clock.settle()

        XCTAssertEqual(whilePaused, .paused)
        XCTAssertEqual(resumed.0, .offline)
        XCTAssertEqual(resumed.1, [0])
        XCTAssertEqual(resumed.2, [])
        XCTAssertEqual(h.core.pollStarts, [0, 10])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(10)))
        XCTAssertEqual(signals(h), [
            "signalErrorResolved(synonym,serverUnreachable)", "signalErrorResolved(synonym,cannotSynchronize)",
        ])
    }

    func testOnlyThePausedStateResumes() async {
        let h = Harness()
        await h.signedIn()
        let saves = h.log.count("saveConfig")

        await h.controller.resumeSync()

        XCTAssertEqual(h.log.count(reconnect), 0)
        XCTAssertEqual(h.log.count("saveConfig"), saves)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    // MARK: "Failed pause or resume keeps choice consistent"

    func testAFailedDisconnectContinuesTheSync() async {
        let h = Harness()
        h.domains.disconnectError = failure
        await h.signedIn()
        await h.clock.advance(to: 10)

        await h.controller.pauseSync()
        await h.clock.advance(to: 45)

        XCTAssertEqual(h.hostLog.warnings, ["disconnect failed: NSError-1005"])
        XCTAssertEqual(h.accounts.savedConfigs.suffix(2).map(\.syncPaused), [true, false])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(40)))
        XCTAssertEqual(h.core.pollStarts, [0, 10, 40])
        XCTAssertFalse(h.domains.disconnected)
        assertChoiceMatchesState(h)
    }

    func testAFailedReconnectStaysPaused() async {
        let h = await paused()
        h.domains.reconnectError = failure

        await h.controller.resumeSync()
        await h.clock.advance(to: 60)
        let failed = (h.controller.state, h.accounts.config?.syncPaused, h.core.pollStarts, signals(h))
        h.domains.reconnectError = nil
        await h.controller.resumeSync()

        XCTAssertEqual(h.hostLog.warnings, ["reconnect failed: NSError-1005"])
        XCTAssertEqual(failed.0, .paused)
        XCTAssertEqual(failed.1, true)
        XCTAssertEqual(failed.2, [0])
        XCTAssertEqual(failed.3, [])
        XCTAssertTrue(h.running != nil)
        XCTAssertEqual(h.core.pollStarts, [0, 60])
        assertChoiceMatchesState(h)
    }

    func testAChoiceThatCannotBeSavedChangesNothing() async {
        let h = Harness()
        await h.signedIn()
        h.accounts.saveConfigError = FakeFailure()

        await h.controller.pauseSync()
        await h.clock.advance(to: 35)

        XCTAssertEqual(h.hostLog.warnings, ["cannot save the pause choice: NSError1"])
        XCTAssertEqual(h.log.count(disconnect), 0)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
        assertChoiceMatchesState(h)
    }

    func testAResumeThatCannotBeSavedStaysPaused() async {
        let h = await paused()
        h.accounts.saveConfigError = FakeFailure()

        await h.controller.resumeSync()

        XCTAssertEqual(h.hostLog.warnings, ["cannot save the pause choice: NSError1"])
        XCTAssertEqual(h.log.count(reconnect), 0)
        XCTAssertEqual(h.controller.state, .paused)
        assertChoiceMatchesState(h)
    }

    // MARK: "Paused state survives a relaunch"

    private func storedPausedAccount(_ h: Harness, domain: Bool = true) {
        h.storeAccount(domain: domain)
        h.accounts.config?.syncPaused = true
    }

    func testLaunchDisconnectsAgainAndNeverRuns() async {
        let h = Harness()
        storedPausedAccount(h)

        await h.controller.start().value
        await h.clock.advance(to: 200)

        XCTAssertEqual(h.states, [.signedOut, .registering, .paused])
        XCTAssertTrue(h.log.contains(inOrder: [add, "isListable", disconnect]))
        XCTAssertEqual(h.log.count(disconnect), 1)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)"), 0)
        XCTAssertEqual(signals(h), [])
        XCTAssertTrue(h.domains.disconnected)
        XCTAssertEqual(h.core.pollStarts, [])
    }

    func testAFailedDisconnectAtLaunchRuns() async {
        let h = Harness()
        storedPausedAccount(h)
        h.domains.disconnectError = failure

        await h.controller.start().value
        await h.clock.advance(to: 35)

        XCTAssertEqual(h.hostLog.warnings, ["disconnect failed: NSError-1005"])
        XCTAssertEqual(h.accounts.config?.syncPaused, false)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
        XCTAssertEqual(h.core.pollStarts, [30])
    }

    func testEnablingTheDomainEndsPaused() async {
        let h = Harness()
        storedPausedAccount(h)
        h.domains.enabled = false

        h.controller.start()
        await h.clock.advance(to: 7)
        let waiting = h.controller.state
        h.domains.enabled = true
        await h.clock.advance(to: 60)

        XCTAssertEqual(waiting, .needsEnable)
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertFalse(h.states.contains { if case .running = $0 { true } else { false } })
        XCTAssertEqual(h.core.pollStarts, [])
    }

    func testAMissingDomainPollsOnceThenEndsPaused() async {
        let h = Harness()
        storedPausedAccount(h, domain: false)

        await h.controller.start().value
        await h.clock.advance(to: 100)

        XCTAssertEqual(h.core.pollStarts, [0])
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertTrue(h.log.contains(inOrder: ["pollOnce", add, disconnect]))
    }

    func testSigningInAgainKeepsTheChoice() async {
        let h = Harness()
        h.accounts.config = AccountConfig(target: .quickConnect(id: "qc"), account: "tester", relayChoice: .ask, syncPaused: true)
        h.domains.ids = [Identifiers.domainID]

        await h.controller.start().value
        let launched = h.controller.state
        await h.signedIn()

        XCTAssertEqual(launched, .needsSignIn)
        XCTAssertEqual(h.accounts.savedConfigs.last?.syncPaused, true)
        XCTAssertEqual(h.controller.state, .paused)
        XCTAssertTrue(h.domains.disconnected)
    }

    // MARK: "Paused app ignores events and can sign out"

    func testNetworkAndWakeEventsDoNotPollWhilePaused() async {
        let h = await paused()
        let changes = h.core.networkChanges

        h.network.send(true)
        await h.clock.settle()
        h.events.send(.didWake)
        await h.clock.settle()
        let afterTrue = h.core.networkChanges
        h.network.send(false)
        await h.clock.advance(to: 100)

        XCTAssertEqual(afterTrue, changes + 2)
        XCTAssertEqual(h.core.pollStarts, [0])
        XCTAssertEqual(h.controller.state, .paused)
    }

    func testSignOutWhilePausedThenANewSignInRuns() async {
        let h = await paused()

        await h.controller.signOut()
        let signedOut = (h.controller.state, h.accounts.config)
        await h.signedIn()
        await h.clock.advance(to: 45)

        XCTAssertEqual(signedOut.0, .signedOut)
        XCTAssertNil(signedOut.1)
        XCTAssertTrue(h.log.contains(inOrder: [disconnect, "shutdown", "remove(synonym)", "deleteSecrets", "clearConfig"]))
        XCTAssertEqual(h.accounts.savedConfigs.last?.syncPaused, false)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(40)))
        XCTAssertEqual(h.core.pollStarts, [0, 10, 40])
    }

    // MARK: "Paused state shows in the menu and settings"

    func testTheMenuItemPausesAndResumes() async {
        let h = Harness()
        await h.signedIn()
        h.controller.menuOpened()
        let offered = h.controller.pauseAction

        await h.controller.togglePause()
        let paused = (h.controller.state, h.controller.menuModel.body, h.controller.pauseAction)
        await h.controller.togglePause()

        XCTAssertEqual(offered, .pause)
        XCTAssertEqual(paused.0, .paused)
        XCTAssertEqual(paused.1, .resume)
        XCTAssertEqual(paused.2, .resume)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(0)))
        XCTAssertEqual(h.controller.menuModel.body, .sync)
    }

    func testNoPauseItemMeansNoAction() async {
        let h = Harness()

        await h.controller.togglePause()

        XCTAssertNil(h.controller.pauseAction)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.log.names, [])
    }

    // MARK: "File provider operations run one at a time"

    func testTheDisconnectWaitsForTheSignalThatRuns() async {
        let h = Harness()
        await h.signedIn()
        h.domains.operationDuration = 10
        await h.clock.advance(to: 40)

        h.launch { await h.controller.retryIssues(.quota) }
        await h.clock.advance(to: 42)
        h.launch { await h.controller.pauseSync() }
        await h.clock.advance(to: 65)

        XCTAssertEqual(h.log.times("signalErrorResolved(synonym,insufficientQuota)"), [40])
        XCTAssertEqual(h.log.times(disconnect), [50])
        XCTAssertEqual(h.domains.maxConcurrentOperations, 1)
        XCTAssertTrue(h.domains.disconnected)
    }

    func testTheRemovalWaitsForTheDisconnectThatRuns() async {
        let h = Harness()
        await h.signedIn()
        h.domains.operationDuration = 10
        await h.clock.advance(to: 40)

        h.launch { await h.controller.pauseSync() }
        await h.clock.advance(to: 42)
        h.launch { await h.controller.signOut() }
        await h.clock.advance(to: 65)

        XCTAssertEqual(h.log.times(disconnect), [40])
        XCTAssertEqual(h.log.times("userVisibleURL").last, 50)
        XCTAssertEqual(h.log.times("remove(synonym)"), [50])
        XCTAssertEqual(h.domains.maxConcurrentOperations, 1)
        XCTAssertEqual(h.controller.state, .signedOut)
    }
}
