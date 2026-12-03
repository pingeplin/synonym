import Shared
import XCTest

@MainActor
final class StorageFetchTests: XCTestCase {
    private let quota = StorageQuota(quotaMb: 4096, usedMb: 1024)
    private let shown = StorageUsage(quotaMb: 4096, usedMb: 1024)

    private func signedIn(quota: StorageQuota?) async -> Harness {
        let h = Harness()
        h.core.quota = quota
        await h.signedIn()
        return h
    }

    // MARK: "Storage is read after polls once per window"

    func testReadsAfterTheFirstPollThenOncePerWindow() async {
        let h = await signedIn(quota: quota)
        let afterSignIn = h.controller.storage

        await h.clock.advance(to: 599)
        let within = h.core.quotaStarts
        await h.clock.advance(to: 605)

        XCTAssertEqual(afterSignIn, shown)
        XCTAssertEqual(within, [0])
        XCTAssertEqual(h.core.quotaStarts, [0, 600])
        XCTAssertEqual(h.core.pollStarts.count, 21)
    }

    func testAFailedPollDoesNotRead() async {
        let h = await signedIn(quota: quota)
        h.core.pollResults = Array(repeating: .success(summary()), count: 19) + [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.clock.advance(to: 605)
        let afterFailedPoll = h.core.quotaStarts
        await h.clock.advance(to: 635)

        XCTAssertEqual(h.core.pollStarts.suffix(2), [600, 630])
        XCTAssertEqual(afterFailedPoll, [0])
        XCTAssertEqual(h.core.quotaStarts, [0, 630])
    }

    func testASlowReadDoesNotDelayThePolls() async {
        let h = Harness()
        h.core.quota = quota
        h.core.quotaDuration = 45
        await h.signedIn()

        await h.clock.advance(to: 44)
        let whileReading = h.controller.storage
        await h.clock.advance(to: 95)

        XCTAssertNil(whileReading)
        XCTAssertEqual(h.controller.storage, shown)
        XCTAssertEqual(h.core.pollStarts, [0, 30, 60, 90])
        XCTAssertEqual(h.core.quotaStarts, [0])
        XCTAssertEqual(h.core.maxConcurrentQuotas, 1)
    }

    func testTheWindowCountsFromTheStartOfTheRead() async {
        let h = Harness()
        h.core.quota = quota
        h.core.quotaDuration = 45
        await h.signedIn()

        await h.clock.advance(to: 605)

        XCTAssertEqual(h.core.quotaStarts, [0, 600])
    }

    // MARK: "Opening the account tab reads storage"

    func testTheAccountTabReadsAtOnceAndRestartsTheWindow() async {
        let h = await signedIn(quota: quota)

        await h.clock.advance(to: 100)
        h.controller.accountTabAppeared()
        await h.clock.advance(to: 695)
        let beforeTheWindowEnds = h.core.quotaStarts
        await h.clock.advance(to: 725)

        XCTAssertEqual(beforeTheWindowEnds, [0, 100])
        XCTAssertEqual(h.core.quotaStarts, [0, 100, 720])
    }

    func testTheAccountTabDoesNotStartASecondRead() async {
        let h = Harness()
        h.core.quotaDuration = 20
        await h.signedIn()

        await h.clock.advance(to: 5)
        h.controller.accountTabAppeared()
        await h.clock.advance(to: 25)

        XCTAssertEqual(h.core.quotaStarts, [0])
        XCTAssertEqual(h.core.maxConcurrentQuotas, 1)
    }

    func testTheAccountTabDoesNotReadWhenNotSignedIn() async {
        let signedOut = Harness()
        signedOut.controller.accountTabAppeared()
        await signedOut.clock.settle()

        let h = await signedIn(quota: quota)
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
        h.controller.accountTabAppeared()
        await h.clock.settle()

        XCTAssertEqual(signedOut.core.quotaStarts, [])
        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(h.core.quotaStarts, [0])
    }

    // MARK: "Storage read results update or keep the row"

    func testASuccessfulNilHidesTheRow() async {
        let h = await signedIn(quota: quota)
        let before = h.controller.storage
        h.core.quota = nil

        h.controller.accountTabAppeared()
        await h.clock.settle()

        XCTAssertEqual(before, shown)
        XCTAssertNil(h.controller.storage)
    }

    func testAFailedReadKeepsTheValueAndChangesNothingElse() async {
        let h = Harness()
        h.core.quota = quota
        h.core.pollResults = [.success(summary(route: .lanIp))]
        await h.signedIn()
        await h.clock.advance(to: 100)
        let (state, route, infos, warnings) = (h.controller.state, h.controller.route, h.hostLog.infos.count, h.hostLog.warnings.count)
        h.core.quotaResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        h.controller.accountTabAppeared()
        await h.clock.settle()
        let afterFailure = (h.controller.storage, h.controller.state, h.controller.route)
        await h.clock.advance(to: 695)
        let beforeTheWindowEnds = h.core.quotaStarts
        await h.clock.advance(to: 725)

        XCTAssertEqual(afterFailure.0, shown)
        XCTAssertEqual(afterFailure.1, state)
        XCTAssertEqual(state, .running(lastSync: h.clock.date(90)))
        XCTAssertEqual(afterFailure.2, route)
        XCTAssertNil(h.controller.lastFailure)
        XCTAssertEqual(h.hostLog.infos.count, infos + 1)
        XCTAssertEqual(h.hostLog.infos.last, "storage quota failed: ServerUnreachable")
        XCTAssertEqual(h.hostLog.warnings.count, warnings)
        XCTAssertEqual(Array(h.core.pollStarts.prefix(6)), [0, 30, 60, 90, 120, 150])
        XCTAssertEqual(beforeTheWindowEnds, [0, 100])
        XCTAssertEqual(h.core.quotaStarts, [0, 100, 720])
    }

    func testAFailedFirstReadShowsNoRow() async {
        let h = Harness()
        h.core.quotaResults = [.failure(CoreError.Api(code: 9999, api: "SYNO.SynologyDrive.Info"))]

        await h.signedIn()

        XCTAssertNil(h.controller.storage)
        XCTAssertEqual(h.core.quotaStarts, [0])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(0)))
    }

    // MARK: "Sign-out and a new core reset storage"

    func testSignOutClearsTheRowAndStopsReading() async {
        let h = await signedIn(quota: quota)
        let before = h.controller.storage

        await h.controller.signOut()
        let afterSignOut = h.controller.storage
        h.controller.accountTabAppeared()
        await h.clock.advance(to: 700)

        XCTAssertEqual(before, shown)
        XCTAssertNil(afterSignOut)
        XCTAssertNil(h.controller.storage)
        XCTAssertEqual(h.core.quotaStarts, [0])
    }

    func testAReadThatEndsAfterSignOutIsDropped() async {
        let h = Harness()
        h.core.quota = quota
        h.core.quotaDuration = 50
        await h.signedIn()

        await h.clock.advance(to: 10)
        await h.controller.signOut()
        await h.clock.advance(to: 60)

        XCTAssertEqual(h.core.quotaStarts, [0])
        XCTAssertNil(h.controller.storage)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testAReadThatHasNotStartedAtSignOutNeverCallsTheCore() async {
        let h = await signedIn(quota: quota)
        await h.clock.advance(to: 100)

        h.controller.accountTabAppeared()
        await h.controller.signOut()
        await h.clock.settle()

        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertEqual(h.core.quotaStarts, [0])
    }

    func testSigningInAgainAfterSignOutReadsAtOnce() async {
        let h = await signedIn(quota: quota)
        await h.clock.advance(to: 40)
        await h.controller.signOut()
        let signedInAgainAt = h.clock.seconds

        await h.signedIn()

        XCTAssertEqual(h.core.quotaStarts, [0, signedInAgainAt])
        XCTAssertLessThan(signedInAgainAt, 600)
        XCTAssertEqual(h.controller.storage, shown)
    }

    func testANewCoreEmptiesTheRowAndIsTheOnlyOneRead() async {
        let h = Harness()
        let replacement = h.another()
        h.factory.cores = [h.core, replacement]
        h.core.quota = quota
        replacement.quota = StorageQuota(quotaMb: 0, usedMb: 300)
        replacement.quotaDuration = 5
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
        let whileNeedsSignIn = h.controller.storage

        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        let whileTheNewCoreReads = h.controller.storage
        await h.clock.advance(to: 36)

        XCTAssertEqual(whileNeedsSignIn, shown)
        XCTAssertNil(whileTheNewCoreReads)
        XCTAssertEqual(h.controller.storage, StorageUsage(quotaMb: 0, usedMb: 300))
        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertEqual(h.core.quotaStarts, [0])
        XCTAssertEqual(replacement.quotaStarts, [30])
    }

    // MARK: "Command-line actions do not read storage"

    func testCommandLineModeNeverReads() async {
        let h = Harness(mode: .commandLine)
        h.core.quota = quota

        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        h.controller.accountTabAppeared()
        await h.clock.settle()

        XCTAssertEqual(h.core.pollStarts, [0])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(0)))
        XCTAssertEqual(h.core.quotaStarts, [])
        XCTAssertNil(h.controller.storage)
    }
}
