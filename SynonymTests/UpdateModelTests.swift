import Combine
import XCTest

@MainActor
final class FakeUpdateEngine: UpdateEngine {
    private(set) var checks = 0

    func checkForUpdates() {
        checks += 1
    }
}

/// Records each reply or cancellation the model hands back to the engine.
@MainActor
final class UpdateReplies {
    private(set) var choices: [UpdateChoice] = []
    private(set) var cancellations = 0

    func reply(_ choice: UpdateChoice) { choices.append(choice) }
    func cancel() { cancellations += 1 }
}

@MainActor
final class UpdateModelTests: XCTestCase {
    private let release = UpdateRelease(version: "1.2.0", page: URL(string: "https://example.com/v1.2.0"))
    private var engine: FakeUpdateEngine!
    private var replies: UpdateReplies!
    private var model: UpdateModel!

    override func setUp() async throws {
        engine = FakeUpdateEngine()
        replies = UpdateReplies()
        model = UpdateModel(engine: engine, currentVersion: "1.1.0")
    }

    private func arriveAtAvailable(downloaded: Bool = false) {
        model.check()
        model.checkStarted(cancel: replies.cancel)
        model.found(release, downloaded: downloaded, reply: replies.reply)
    }

    private func arriveAtReadyToInstall() {
        arriveAtAvailable()
        model.download()
        model.downloadStarted(cancel: replies.cancel)
        model.extractionStarted()
        model.extracted(1)
        model.readyToInstall(reply: replies.reply)
    }

    func testCheckAsksTheEngineAndShowsTheRelease() {
        XCTAssertEqual(model.state, .idle)

        model.check()
        XCTAssertEqual(engine.checks, 1)
        XCTAssertEqual(model.state, .checking)

        model.checkStarted(cancel: replies.cancel)
        model.found(release, downloaded: false, reply: replies.reply)
        XCTAssertEqual(model.state, .available(release))
        XCTAssertEqual(replies.choices, [])
    }

    func testDownloadRepliesInstallAndReportsProgress() {
        arriveAtAvailable()

        model.download()
        XCTAssertEqual(replies.choices, [.install])

        var seen: [UpdateState] = []
        model.downloadStarted(cancel: replies.cancel)
        seen.append(model.state)
        model.expectedLength(200)
        seen.append(model.state)
        model.received(50)
        seen.append(model.state)
        model.received(50)
        seen.append(model.state)
        XCTAssertEqual(seen, [
            .downloading(release, fraction: nil),
            .downloading(release, fraction: 0),
            .downloading(release, fraction: 0.25),
            .downloading(release, fraction: 0.5),
        ])
    }

    func testInstallAndRelaunchRepliesInstallOnce() {
        arriveAtReadyToInstall()
        XCTAssertEqual(model.state, .readyToInstall(release))
        XCTAssertEqual(replies.choices, [.install])

        model.installAndRelaunch()
        model.installAndRelaunch()
        XCTAssertEqual(replies.choices, [.install, .install])

        model.installing()
        XCTAssertEqual(model.state, .installing(release))
    }

    func testNoUpdateStaysVisibleAfterTheSessionEnds() {
        model.check()
        model.checkStarted(cancel: replies.cancel)

        model.notFound()
        model.dismissed()

        XCTAssertEqual(model.state, .upToDate)
        XCTAssertTrue(model.canCheck)
    }

    func testTheRelaunchedAppShowsItsOwnVersion() {
        model.installed()
        model.dismissed()

        XCTAssertEqual(model.state, .installed(version: "1.1.0"))
    }

    func testAnUpdateDownloadedEarlierOnlyNeedsInstalling() {
        arriveAtAvailable(downloaded: true)
        XCTAssertEqual(model.state, .readyToInstall(release))

        model.download()
        XCTAssertEqual(replies.choices, [])

        model.installAndRelaunch()
        XCTAssertEqual(replies.choices, [.install])
    }

    func testFractionStopsAtOneAndIsUnknownWithoutALength() {
        arriveAtAvailable()
        model.download()
        model.downloadStarted(cancel: replies.cancel)

        model.received(10)
        XCTAssertEqual(model.state, .downloading(release, fraction: nil))

        model.expectedLength(0)
        XCTAssertEqual(model.state, .downloading(release, fraction: nil))

        model.expectedLength(100)
        model.received(500)
        XCTAssertEqual(model.state, .downloading(release, fraction: 1))
    }

    func testActionsOutsideTheirStateDoNothing() {
        model.check()
        model.check()
        XCTAssertEqual(engine.checks, 1)

        model.checkStarted(cancel: replies.cancel)
        model.installAndRelaunch()
        model.download()
        model.found(release, downloaded: false, reply: replies.reply)
        model.download()
        model.download()
        XCTAssertEqual(replies.choices, [.install])

        model.downloadStarted(cancel: replies.cancel)
        model.check()
        model.installAndRelaunch()
        XCTAssertEqual(engine.checks, 1)
        XCTAssertEqual(replies.choices, [.install])
    }

    func testCancelStopsTheDownload() {
        arriveAtAvailable()
        model.download()
        model.downloadStarted(cancel: replies.cancel)

        model.cancel()
        model.dismissed()

        XCTAssertEqual(replies.cancellations, 1)
        XCTAssertEqual(model.state, .idle)
    }

    func testCancelDeclinesAnOfferedRelease() {
        arriveAtAvailable()

        model.cancel()
        model.dismissed()

        XCTAssertEqual(replies.choices, [.dismiss])
        XCTAssertEqual(model.state, .idle)
    }

    func testTheDebugBuildHasNoUpdater() {
        let model = UpdateModel(engine: nil, currentVersion: "0.1.0")

        model.check()

        XCTAssertEqual(model.state, .unavailable)
        XCTAssertFalse(model.canCheck)
    }

    func testAFailedCheckStaysVisibleAndCanBeRetried() {
        model.check()
        model.checkStarted(cancel: replies.cancel)

        model.failed("網路中斷")
        model.dismissed()

        XCTAssertEqual(model.state, .failed("網路中斷"))
        XCTAssertTrue(model.canCheck)
        model.check()
        XCTAssertEqual(engine.checks, 2)
    }

    func testTheInstallWaitsForTransfers() {
        let transferring = CurrentValueSubject<Bool, Never>(true)
        model = UpdateModel(engine: engine, currentVersion: "1.1.0", transferring: transferring)
        arriveAtAvailable(downloaded: true)
        XCTAssertTrue(model.isWaitingForTransfers)

        model.installAndRelaunch()
        XCTAssertEqual(replies.choices, [])

        transferring.send(false)
        XCTAssertFalse(model.isWaitingForTransfers)
        model.installAndRelaunch()
        XCTAssertEqual(replies.choices, [.install])
    }

    func testTransfersDoNotBlockTheDownload() {
        model = UpdateModel(engine: engine, currentVersion: "1.1.0", transferring: Just(true))
        arriveAtAvailable()

        XCTAssertFalse(model.isWaitingForTransfers)
        model.download()

        XCTAssertEqual(replies.choices, [.install])
    }
}
