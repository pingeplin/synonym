import Shared
import XCTest

@MainActor
final class PollingTests: XCTestCase {
    func testPollsEveryIntervalFromThePreviousStart() async {
        let h = Harness()
        await h.signedIn()

        await h.clock.advance(to: 95)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 60, 90])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(90)))
    }

    func testNewJournalRowsSignalTheWorkingSet() async {
        let h = Harness()
        await h.signedIn()
        let signalsAtSignIn = h.log.count("signalWorkingSet(synonym)")
        h.core.pollResults = [.success(summary(journalAdded: 2)), .success(summary(journalAdded: 0))]

        await h.clock.advance(to: 30)
        let afterChanges = h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn
        await h.clock.advance(to: 60)

        XCTAssertEqual(signalsAtSignIn, 1)
        XCTAssertEqual(afterChanges, 1)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn, 1)
    }

    func testFailedSignalKeepsPolling() async {
        let h = Harness()
        await h.signedIn()
        h.domains.signalError = FakeFailure()
        h.core.pollResults = [.success(summary(journalAdded: 2))]

        await h.clock.advance(to: 30)
        let state = h.controller.state
        await h.clock.advance(to: 60)

        XCTAssertEqual(state, .running(lastSync: h.clock.date(30)))
        XCTAssertEqual(h.core.pollStarts, [0, 30, 60])
    }

    func testNewIntervalCountsFromTheChange() async {
        let h = Harness()
        await h.signedIn()

        await h.clock.advance(to: 10)
        h.controller.setPollInterval(60)
        await h.clock.advance(to: 75)

        XCTAssertEqual(h.core.pollStarts, [0, 70])
        XCTAssertEqual(h.accounts.config?.pollIntervalSeconds, 60)
    }

    func testIntervalIsClampedTo10Through600() async {
        let h = Harness()
        await h.signedIn()

        h.controller.setPollInterval(5)
        let low = h.accounts.config?.pollIntervalSeconds
        h.controller.setPollInterval(1000)

        XCTAssertEqual(low, 10)
        XCTAssertEqual(h.accounts.config?.pollIntervalSeconds, 600)
    }

    func testDiscrepanciesAreLoggedAndSignalled() async {
        let h = Harness()
        await h.signedIn()
        let signalsAtSignIn = h.log.count("signalWorkingSet(synonym)")
        let warnings = h.hostLog.warnings.count
        h.core.reconcileResults = [.success(3)]

        await h.clock.advance(to: 30)

        XCTAssertEqual(h.hostLog.warnings.count, warnings + 1)
        XCTAssertTrue(h.hostLog.warnings.last?.contains("3") ?? false)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn, 1)
    }

    func testNoDiscrepanciesNoWarningNoSignal() async {
        let h = Harness()
        await h.signedIn()
        let signalsAtSignIn = h.log.count("signalWorkingSet(synonym)")
        let warnings = h.hostLog.warnings.count
        h.core.reconcileResults = [.success(nil), .success(0)]

        await h.clock.advance(to: 60)

        XCTAssertEqual(h.hostLog.warnings.count, warnings)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn, 0)
    }

    func testReconcileErrorKeepsRunning() async {
        let h = Harness()
        await h.signedIn()
        h.core.reconcileResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 30)
        let state = h.controller.state
        await h.clock.advance(to: 60)

        XCTAssertEqual(state, .running(lastSync: h.clock.date(30)))
        XCTAssertEqual(h.core.pollStarts, [0, 30, 60])
    }

    func testFailedPollDoesNotReconcile() async {
        let h = Harness()
        await h.signedIn()
        let reconciles = h.log.count("reconcileIfDue")
        h.core.pollResults = [.failure(CoreError.Internal(detail: "x"))]

        await h.clock.advance(to: 30)

        XCTAssertEqual(h.log.count("reconcileIfDue"), reconciles)
    }

    func testPollsNeverOverlapAndADueTimeDuringAPollIsSkipped() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollDuration = 45

        await h.clock.advance(to: 40)
        h.controller.syncNow()
        await h.clock.advance(to: 100)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 90])
        XCTAssertEqual(h.core.maxConcurrentPolls, 1)
    }

    func testNetworkBackPollsAtOnce() async {
        let h = Harness()
        await h.signedIn()
        h.network.send(false)
        await h.clock.advance(to: 5)
        let offline = h.controller.state

        h.network.send(true)
        await h.clock.settle()

        XCTAssertEqual(offline, .offline)
        XCTAssertEqual(h.core.networkChanges, 1)
        XCTAssertEqual(h.core.pollStarts, [0, 5])
        XCTAssertTrue(h.log.contains(inOrder: ["networkChanged", "pollOnce"]))
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(5)))
    }

    func testNetworkLostStopsPolling() async {
        let h = Harness()
        await h.signedIn()

        h.network.send(false)
        await h.clock.advance(to: 120)

        XCTAssertEqual(h.controller.state, .offline)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    func testWakePollsAtOnce() async {
        let h = Harness()
        await h.signedIn()
        await h.clock.advance(to: 12)

        h.events.send(.didWake)
        await h.clock.settle()

        XCTAssertEqual(h.core.networkChanges, 1)
        XCTAssertEqual(h.core.pollStarts, [0, 12])
    }

    func testWakeWhileOfflineDoesNotPoll() async {
        let h = Harness()
        await h.signedIn()
        h.network.send(false)
        await h.clock.advance(to: 12)

        h.events.send(.didWake)
        await h.clock.settle()

        XCTAssertEqual(h.core.pollStarts, [0])
        XCTAssertEqual(h.controller.state, .offline)
    }

    func testUnreachableKeepsPollingAndRecovers() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 30)
        let failed = h.controller.state
        await h.clock.advance(to: 60)

        XCTAssertEqual(failed, .error(.unreachable))
        XCTAssertEqual(h.core.networkChanges, 0)
        XCTAssertEqual(h.core.pollStarts, [0, 30, 60])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(60)))
    }

    func testNetworkEventsInOtherStatesDoNotPoll() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)

        h.network.send(true)
        await h.clock.settle()
        let afterTrue = h.controller.state
        h.network.send(false)
        await h.clock.settle()

        XCTAssertEqual(afterTrue, .needsSignIn)
        XCTAssertEqual(h.core.networkChanges, 1)
        XCTAssertEqual(h.core.pollStarts, [0, 30])
        XCTAssertEqual(h.controller.state, .needsSignIn)
    }

    func testNetworkChangesDuringAPollBecomeOnePollAfterIt() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollDuration = 20
        await h.clock.advance(to: 30)

        await h.clock.advance(to: 35)
        h.network.send(true)
        await h.clock.advance(to: 38)
        h.network.send(true)
        await h.clock.advance(to: 75)

        XCTAssertEqual(h.core.networkChanges, 2)
        XCTAssertEqual(h.core.pollStarts, [0, 30, 50])
        XCTAssertEqual(h.core.maxConcurrentPolls, 1)
    }

    func testOtherPollErrorsAreLoggedAndPollingGoesOn() async {
        for error in [CoreError.Api(code: 1002, api: "SYNO.SynologyDrive.Files"), CoreError.Internal(detail: "db")] {
            let h = Harness()
            await h.signedIn()
            h.core.pollResults = [.failure(error)]

            await h.clock.advance(to: 30)
            let state = h.controller.state
            await h.clock.advance(to: 60)

            XCTAssertEqual(state, .running(lastSync: h.clock.date(0)), "\(error)")
            XCTAssertTrue(h.hostLog.warnings.contains { $0.contains(variantName(error)) }, "\(error)")
            XCTAssertEqual(h.core.pollStarts, [0, 30, 60], "\(error)")
        }
    }

    private func routeLines(_ h: Harness) -> [String] {
        h.controller.statusLines.filter { $0.hasPrefix("連線方式：") }
    }

    func testEachRouteHasItsOwnLine() async {
        let expected: [(ConnectionRoute, String)] = [
            (.lanSmartDns, "連線方式：區域網路直連"),
            (.lanIp, "連線方式：區域網路直連"),
            (.ddns, "連線方式：DDNS 直連"),
            (.wanSmartDns, "連線方式：網際網路直連"),
            (.wanIp, "連線方式：網際網路直連"),
            (.relay, "連線方式：Synology 中繼"),
            (.direct, "連線方式：直接位址"),
        ]
        for (route, line) in expected {
            let h = Harness()
            await h.signedIn()
            let before = routeLines(h)
            h.core.pollResults = [.success(summary(route: route))]

            await h.clock.advance(to: 30)

            XCTAssertEqual(before, [], "\(route)")
            XCTAssertEqual(h.controller.route, route)
            XCTAssertEqual(routeLines(h), [line], "\(route)")
            XCTAssertFalse(h.controller.statusLines.contains("透過 Synology relay 連線"), "\(route)")
        }
    }

    func testTheLineFollowsTheLatestPoll() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.success(summary(route: .relay)), .success(summary(route: .lanIp))]

        await h.clock.advance(to: 30)
        let first = routeLines(h)
        await h.clock.advance(to: 60)

        XCTAssertEqual(first, ["連線方式：Synology 中繼"])
        XCTAssertEqual(routeLines(h), ["連線方式：區域網路直連"])
        XCTAssertFalse(h.controller.statusLines.contains { $0.contains("Synology 中繼") })
    }

    func testNoRouteNoLine() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.success(summary(route: .relay)), .success(summary(route: nil))]

        await h.clock.advance(to: 30)
        let shown = routeLines(h)
        await h.clock.advance(to: 60)

        XCTAssertEqual(shown, ["連線方式：Synology 中繼"])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(60)))
        XCTAssertEqual(routeLines(h), [])
    }

    func testSignOutRemovesTheLine() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.success(summary(route: .ddns))]
        await h.clock.advance(to: 30)
        let shown = routeLines(h)

        await h.controller.signOut()

        XCTAssertEqual(shown, ["連線方式：DDNS 直連"])
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(routeLines(h), [])
        XCTAssertNil(h.controller.route)
    }

    func testAFailedPollRemovesTheLineUntilTheNextSuccess() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [
            .success(summary(route: .lanIp)),
            .failure(CoreError.ServerUnreachable(detail: "x")),
            .success(summary(route: .relay)),
        ]

        await h.clock.advance(to: 30)
        let shown = routeLines(h)
        await h.clock.advance(to: 60)
        let failed = (h.controller.state, routeLines(h))
        await h.clock.advance(to: 90)

        XCTAssertEqual(shown, ["連線方式：區域網路直連"])
        XCTAssertEqual(failed.0, .error(.unreachable))
        XCTAssertEqual(failed.1, [])
        XCTAssertEqual(routeLines(h), ["連線方式：Synology 中繼"])
    }

    func testAFailedPollThatKeepsTheStateRunningAlsoRemovesTheLine() async {
        for error in [CoreError.Api(code: 1002, api: "SYNO.SynologyDrive.Files"), CoreError.Internal(detail: "db")] {
            let h = Harness()
            await h.signedIn()
            h.core.pollResults = [.success(summary(route: .lanIp)), .failure(error)]

            await h.clock.advance(to: 30)
            let shown = routeLines(h)
            await h.clock.advance(to: 60)

            XCTAssertEqual(shown, ["連線方式：區域網路直連"], "\(error)")
            guard case .running = h.controller.state else {
                return XCTFail("\(error): \(h.controller.state)")
            }
            XCTAssertEqual(routeLines(h), [], "\(error)")
        }
    }

    func testTheLineIsShownOnlyWhileTheStatePolls() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.success(summary(route: .wanIp))]
        await h.clock.advance(to: 30)
        let shown = routeLines(h)

        h.network.send(false)
        await h.clock.settle()

        XCTAssertEqual(shown, ["連線方式：網際網路直連"])
        XCTAssertEqual(h.controller.state, .offline)
        XCTAssertEqual(routeLines(h), [])
    }

    func testScheduleCountsFromThePollBeforeALongRegistration() async {
        let h = Harness()
        h.storeAccount(domain: false)
        h.probe.unlistableChecks = 3

        h.controller.start()
        await h.clock.advance(to: 15)
        let registered = h.controller.state
        await h.clock.advance(to: 40)

        XCTAssertEqual(registered, .running(lastSync: h.clock.date(0)))
        XCTAssertEqual(h.core.pollStarts, [0, 30])
    }
}
