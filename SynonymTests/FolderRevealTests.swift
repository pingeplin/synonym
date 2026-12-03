import Shared
import XCTest

/// 「在 Finder 中顯示」 of the 進階 tab (spec 2611.0007, "Reveal in Finder opens the synced folder").
@MainActor
final class FolderRevealTests: XCTestCase {
    func testRevealShowsTheFolderOfTheDomain() async {
        let h = Harness()
        h.domains.url = URL(fileURLWithPath: "/Users/tester/Library/CloudStorage/Synonym-Reveal")
        await h.signedIn()
        let state = h.controller.state
        let lookups = h.log.count("userVisibleURL")

        await h.controller.revealFolder()

        XCTAssertEqual(h.revealer.revealed, [URL(fileURLWithPath: "/Users/tester/Library/CloudStorage/Synonym-Reveal")])
        XCTAssertEqual(h.log.count("userVisibleURL"), lookups + 1)
        XCTAssertEqual(h.controller.state, state)
        XCTAssertTrue(h.hostLog.warnings.isEmpty)
    }

    func testMissingFolderIsLoggedAndChangesNothing() async {
        let h = Harness()
        await h.signedIn()
        let state = h.controller.state
        h.domains.urlFails = true

        await h.controller.revealFolder()

        XCTAssertTrue(h.revealer.revealed.isEmpty)
        XCTAssertEqual(h.hostLog.warnings, ["cannot find the sync folder: NSError-1005"])
        XCTAssertEqual(h.controller.state, state)
    }

    func testNothingIsRevealedWhileTheExtensionDoesNotRun() async {
        for arrangement in [ScreenState.signedOut, .needsEnable, .registering, .registerFailed] {
            let h = Harness()
            await arrangement.arrange(h)
            let lookups = h.log.count("userVisibleURL")

            await h.controller.revealFolder()

            XCTAssertNotEqual(ExtensionStatus(h.controller.state), .running, arrangement.name)
            XCTAssertTrue(h.revealer.revealed.isEmpty, arrangement.name)
            XCTAssertEqual(h.log.count("userVisibleURL"), lookups, arrangement.name)
        }
    }

    func testOnlyARunningExtensionCanRevealTheFolder() {
        let all: [ExtensionStatus] = [.running, .needsEnable, .preparing, .failed, .signedOut, .paused]
        XCTAssertEqual(all.map(\.canRevealFolder), [true, false, false, false, false, true])
    }
}
