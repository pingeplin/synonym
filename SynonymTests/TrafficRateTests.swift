import Shared
import XCTest

/// H43 of spec 2611.0007: the download and upload rates in the menu.
@MainActor
final class TrafficRateTests: XCTestCase {
    private func rateLines(_ h: Harness) -> [String] {
        h.controller.statusLines.filter { $0.hasPrefix("下載：") }
    }

    private func sample(up: UInt64, down: UInt64, at seconds: Double) -> TrafficSample {
        TrafficSample(totals: TrafficTotals(up: up, down: down), at: FakeClock.origin.addingTimeInterval(seconds))
    }

    /// Signed in with the menu open; after 2 seconds the rates of both reads were shown.
    private func afterTwoReads() async -> Harness {
        let h = Harness()
        await h.signedIn()
        h.controller.menuOpened()
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 2)
        return h
    }

    // MARK: Sampling and display

    func testH43RatesAreShownFromTheSecondRead() async {
        let h = Harness()
        h.core.pollResults = [.success(summary(route: .lanIp))]
        await h.signedIn()

        h.controller.menuOpened()
        let opened = h.controller.statusLines
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 1)
        let moving = rateLines(h)
        await h.clock.advance(to: 2)

        XCTAssertEqual(Array(opened.dropFirst()), ["連線方式：區域網路直連", "下載：—　上傳：—"])
        XCTAssertEqual(moving, ["下載：2.5 MB/s　上傳：500 KB/s"])
        XCTAssertEqual(rateLines(h), ["下載：0 KB/s　上傳：0 KB/s"])
    }

    func testH43NoRateLineBeforeTheMenuOpens() async {
        let h = Harness()
        await h.signedIn()

        await h.clock.advance(to: 5)

        XCTAssertEqual(rateLines(h), [])
        XCTAssertEqual(h.traffic.reads, 0)
    }

    func testH43ClosingTheMenuStopsSamplingAndDropsTheReads() async {
        let h = await afterTwoReads()
        let shown = rateLines(h)

        h.controller.menuClosed()
        let closed = rateLines(h)
        let readsAtClose = h.traffic.reads
        await h.clock.advance(to: 7)
        let readsWhileClosed = h.traffic.reads
        h.traffic.current = TrafficTotals(up: 900_000, down: 9_000_000)
        h.controller.menuOpened()
        let reopened = rateLines(h)
        await h.clock.advance(to: 8)

        XCTAssertEqual(shown, ["下載：0 KB/s　上傳：0 KB/s"])
        XCTAssertEqual(closed, [])
        XCTAssertEqual(readsAtClose, 3)
        XCTAssertEqual(readsWhileClosed, readsAtClose)
        XCTAssertEqual(reopened, ["下載：—　上傳：—"])
        XCTAssertEqual(rateLines(h), ["下載：0 KB/s　上傳：0 KB/s"], "the bytes counted while the menu was closed are not a rate")
    }

    /// `skew` moves `now` back at the third read: to the time of the second read, or before it.
    func testH43AReadWithoutLaterTimeKeepsTheRateAndBecomesTheBaseline() async {
        for skew in [-1.0, -1.5] {
            let h = Harness()
            let sleeper = SkewedSleeper(clock: h.clock)
            h.sleeper = sleeper
            await h.signedIn()
            h.controller.menuOpened()
            h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
            await h.clock.advance(to: 1)
            let before = rateLines(h)

            sleeper.skew = skew
            h.traffic.current = TrafficTotals(up: 600_000, down: 3_500_000)
            await h.clock.advance(to: 2)
            let notLater = rateLines(h)
            h.traffic.current = TrafficTotals(up: 700_000, down: 5_500_000)
            await h.clock.advance(to: 3)

            XCTAssertEqual(before, ["下載：2.5 MB/s　上傳：500 KB/s"], "\(skew)")
            XCTAssertEqual(notLater, before, "\(skew)")
            XCTAssertEqual(h.traffic.reads, 4, "\(skew)")
            XCTAssertEqual(rateLines(h), ["下載：2.0 MB/s　上傳：100 KB/s"], "\(skew)")
        }
    }

    func testH43ASecondOpenStartsNoSecondSampler() async {
        let h = Harness()
        await h.signedIn()

        h.controller.menuOpened()
        h.controller.menuOpened()
        await h.clock.advance(to: 3)

        XCTAssertEqual(h.traffic.reads, 4)
    }

    func testH43NoRateLineWhileSignedOut() async {
        let h = Harness()

        h.controller.menuOpened()
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 2)

        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.controller.statusLines, ["尚未登入"])
    }

    func testH43SignOutRemovesTheRateLine() async {
        let h = Harness()
        await h.signedIn()
        h.controller.menuOpened()
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 1)
        let shown = rateLines(h)

        await h.controller.signOut()

        XCTAssertEqual(shown, ["下載：2.5 MB/s　上傳：500 KB/s"])
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(rateLines(h), [])
    }

    // MARK: Rate calculation

    func testH43RateIsTheDifferencePerSecondRoundedDown() {
        let rate = TrafficRate.between(sample(up: 100, down: 1000, at: 0), sample(up: 400, down: 4001, at: 2))

        XCTAssertEqual(rate, TrafficRate(up: 150, down: 1500))
    }

    func testH43NoRateWhenTheTimeDidNotMoveForward() {
        let earlier = sample(up: 100, down: 1000, at: 2)

        XCTAssertNil(TrafficRate.between(earlier, sample(up: 400, down: 4001, at: 2)))
        XCTAssertNil(TrafficRate.between(earlier, sample(up: 400, down: 4001, at: 1)))
    }

    func testH43ASmallerTotalGivesZeroForThatDirectionOnly() {
        let rate = TrafficRate.between(sample(up: 100, down: 1000, at: 0), sample(up: 400, down: 10, at: 2))

        XCTAssertEqual(rate, TrafficRate(up: 150, down: 0))
    }

    // MARK: Rate text

    func testH43RateText() {
        let expected: [(UInt64, String)] = [
            (0, "0 KB/s"),
            (499, "0 KB/s"),
            (500, "1 KB/s"),
            (999_499, "999 KB/s"),
            (999_500, "1.0 MB/s"),
            (1_250_000, "1.3 MB/s"),
            (12_340_000, "12.3 MB/s"),
        ]
        for (bytesPerSecond, text) in expected {
            XCTAssertEqual(TrafficRateText.text(bytesPerSecond: bytesPerSecond), text, "\(bytesPerSecond)")
        }
    }

    func testH43RateLineHasDownloadFirstAndAFullWidthSpace() {
        XCTAssertEqual(TrafficRateText.line(TrafficRate(up: 1_000, down: 2_000_000)), "下載：2.0 MB/s　上傳：1 KB/s")
        XCTAssertEqual(TrafficRateText.line(nil), "下載：—　上傳：—")
        XCTAssertTrue(TrafficRateText.line(nil).unicodeScalars.contains("\u{3000}"))
    }
}
