import FileProvider
import Shared
import XCTest

/// When the HostApp calls `signalErrorResolved` (spec 2611.0007, H74–H75).
@MainActor
final class ErrorSignalTests: XCTestCase {
    private let unreachable = "signalErrorResolved(synonym,serverUnreachable)"
    private let cannotSynchronize = "signalErrorResolved(synonym,cannotSynchronize)"
    private let notAuthenticated = "signalErrorResolved(synonym,notAuthenticated)"
    private let quota = "signalErrorResolved(synonym,insufficientQuota)"

    private func signals(_ h: Harness) -> [String] {
        h.log.names.filter { $0.hasPrefix("signalErrorResolved") }
    }

    private func lockedSnapshot(_ h: Harness) -> ActivitySnapshot {
        let issue = IssueRecord(
            itemID: "file-1", parentID: "folder-1", name: "a.bin", operation: .modifyContent, errorClass: .locked,
            action: .reveal, firstSeen: h.milliseconds(1), lastSeen: h.milliseconds(1)
        )
        return ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(1), issues: [issue])
    }

    // MARK: H74.1

    func testH74LaunchSignalsOnceAfterTheRegistration() async {
        let h = Harness()
        h.storeAccount()

        await h.controller.start().value
        await h.clock.advance(to: 65)

        XCTAssertTrue(h.log.contains(inOrder: [
            "relay.start", "add(synonym,\(Identifiers.domainDisplayName))", "signalWorkingSet(synonym)", unreachable, cannotSynchronize,
        ]))
        XCTAssertEqual(signals(h), [unreachable, cannotSynchronize])
        XCTAssertEqual(h.core.pollStarts, [30, 60])
    }

    func testH74WithoutTheRelayOnlyTheLaunchSignalIsSent() async {
        let h = Harness()
        h.storeAccount()
        h.relay.startError = FakeFailure()

        await h.controller.start().value

        XCTAssertEqual(signals(h), [cannotSynchronize])
    }

    func testH74AFirstSignInAfterASignedOutLaunchSignalsNothing() async {
        let h = Harness()

        await h.controller.start().value
        await h.signedIn()
        await h.clock.advance(to: 35)

        XCTAssertEqual(h.core.pollStarts, [0, 30])
        XCTAssertEqual(signals(h), [])
    }

    // MARK: H74.2

    func testH74SigningInAgainSignalsNotAuthenticatedThenUnreachable() async {
        let h = Harness()
        await ScreenState.needsSignIn.arrange(h)
        let before = signals(h)

        await h.signedIn()

        XCTAssertEqual(before, [])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
        XCTAssertEqual(signals(h), [notAuthenticated, unreachable])
        XCTAssertGreaterThan(h.log.index(of: notAuthenticated) ?? -1, h.log.names.lastIndex(of: "isListable") ?? .max)
    }

    // MARK: H74.3

    func testH74APollThatSucceedsAfterAFailedOneSignalsOnce() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 95)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 60, 90])
        XCTAssertEqual(h.log.times(unreachable), [60])
        XCTAssertEqual(signals(h), [unreachable])
    }

    func testH74AnyFailedPollCounts() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(FakeFailure())]

        await h.clock.advance(to: 65)

        XCTAssertEqual(h.log.times(unreachable), [60])
    }

    func testH74ThePollAfterOfflineSignals() async {
        let h = Harness()
        await ScreenState.offline.arrange(h)
        let whileOffline = signals(h)

        h.network.send(true)
        await h.clock.settle()

        XCTAssertEqual(whileOffline, [])
        XCTAssertEqual(h.core.pollStarts, [0, 5])
        XCTAssertEqual(signals(h), [unreachable])
    }

    func testH74SuccessfulPollsInARowSignalNothing() async {
        let h = Harness()
        await h.signedIn()

        await h.clock.advance(to: 95)

        XCTAssertEqual(h.core.pollStarts, [0, 30, 60, 90])
        XCTAssertEqual(signals(h), [])
    }

    // MARK: H74.4

    func testH74ALockedIssueSignalsAfterEachSuccessfulPoll() async {
        let h = Harness()
        await h.signedIn()
        h.activity.snapshot = lockedSnapshot(h)

        await h.clock.advance(to: 65)
        let whileLocked = h.log.times(unreachable)
        h.activity.snapshot = ActivitySnapshot(writer: "w", writtenAt: h.milliseconds(65))
        await h.clock.advance(to: 95)

        XCTAssertEqual(whileLocked, [30, 60])
        XCTAssertEqual(h.log.times(unreachable), [30, 60])
        XCTAssertEqual(h.core.pollStarts, [0, 30, 60, 90])
    }

    func testH74ARecoveryWithALockedIssueSignalsOnce() async {
        let h = Harness()
        await h.signedIn()
        h.activity.snapshot = lockedSnapshot(h)
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 65)

        XCTAssertEqual(h.log.times(unreachable), [60])
    }

    // MARK: H74.6

    func testH74ARequestWaitsWhilePaused() async {
        let h = Harness()
        await h.signedIn()
        await h.controller.pauseSync()

        await h.controller.retryIssues(.quota)
        let whilePaused = signals(h)
        await h.controller.resumeSync()

        XCTAssertEqual(whilePaused, [])
        XCTAssertEqual(signals(h), [quota, cannotSynchronize])
    }

    func testH74SignOutDropsTheWaitingRequests() async {
        let h = Harness()
        await h.signedIn()
        await h.controller.pauseSync()
        await h.controller.retryIssues(.quota)

        await h.controller.signOut()
        await h.signedIn()
        await h.clock.advance(to: 35)

        XCTAssertEqual(h.core.pollStarts, [0, 0, 30])
        XCTAssertEqual(signals(h), [])
    }

    // MARK: H74.7

    func testH74AFailedSignalIsLoggedAndNotSentAgain() async {
        let h = Harness()
        await h.signedIn()
        h.domains.resolveError = NSFileProviderError(.noSuchItem)
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 95)

        XCTAssertEqual(h.hostLog.infos.filter { $0.contains("signalErrorResolved") }, [
            "signalErrorResolved(serverUnreachable) failed: NSError-1005",
        ])
        XCTAssertEqual(h.hostLog.warnings, [])
        XCTAssertEqual(h.log.times(unreachable), [60])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(90)))
    }

    // MARK: H74.8

    func testH74CommandLineModeNeverSignalsAndNeverReadsTheActivity() async {
        let h = Harness(mode: .commandLine)
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        let failed = h.controller.state
        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        await h.controller.retryIssues(.quota)

        XCTAssertEqual(failed, .error(.unreachable))
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(0)))
        XCTAssertEqual(h.core.pollStarts, [0, 0])
        XCTAssertEqual(signals(h), [])
        XCTAssertEqual(h.activity.reads, 0)
    }

    // MARK: H75

    func testH75WhatEachErrorClassSignals() {
        XCTAssertEqual(ErrorClass.allCases, [.quota, .illegalName, .permission, .locked, .other])
        XCTAssertEqual(ErrorClass.allCases.map(ResolvableError.init(retrying:)), [
            .insufficientQuota, .cannotSynchronize, .cannotSynchronize, .serverUnreachable, nil,
        ])
    }

    func testH75RetrySignalsAtOnceInEachSyncingState() async {
        let running = Harness()
        await running.signedIn()
        let unreachableState = Harness()
        await ScreenState.unreachable.arrange(unreachableState)
        let offline = Harness()
        await ScreenState.offline.arrange(offline)

        for h in [running, unreachableState, offline] {
            let state = h.controller.state
            let at = h.clock.seconds

            await h.controller.retryIssues(.quota)

            XCTAssertEqual(signals(h), [quota], "\(state)")
            XCTAssertEqual(h.log.times(quota), [at], "\(state)")
            XCTAssertEqual(h.controller.state, state)
        }
    }

    func testH75EachRetrySendsItsOwnKindOnce() async {
        let h = Harness()
        await h.signedIn()

        await h.controller.retryIssues(.illegalName)
        await h.controller.retryIssues(.locked)
        await h.controller.retryIssues(.other)
        await h.controller.retryIssues(.permission)

        XCTAssertEqual(signals(h), [cannotSynchronize, unreachable, cannotSynchronize])
    }

    func testH75AFailedRetryIsOnlyLogged() async {
        let h = Harness()
        await h.signedIn()
        h.domains.resolveError = NSFileProviderError(.noSuchItem)

        await h.controller.retryIssues(.quota)

        XCTAssertEqual(h.hostLog.infos.last, "signalErrorResolved(insufficientQuota) failed: NSError-1005")
        XCTAssertEqual(h.hostLog.warnings, [])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(0)))
    }
}
