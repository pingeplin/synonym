import Shared
import XCTest

/// How a state maps to the menu-bar mark, the menu and the 帳號 tab (spec 2611.0007, H44–H46).
@MainActor
final class PresentationTests: XCTestCase {
    private static let states: [HostState] = [
        .signedOut, .registering, .needsEnable, .running(lastSync: nil), .offline, .needsSignIn,
        .needsRelayConsent, .needsCertificateTrust(expected: "E", actual: "A"), .signingOut,
        .error(.unreachable), .error(.registerFailed(retries: 1, waited: 2)), .error(.removeFailed(recoveries: 1, waited: 2)),
    ]

    func testH44MarkVariantOfEveryState() {
        let expected: [MarkVariant] = [
            .notReady, .notReady, .attention, .connected, .offline, .attention,
            .attention, .attention, .notReady,
            .offline, .attention, .attention,
        ]
        XCTAssertEqual(Self.states.map(MarkVariant.init), expected)
    }

    func testH45MenuBodyAndToneOfEveryState() {
        let models = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil) }
        XCTAssertEqual(models.map(\.body), [
            .signIn, .none, .enableExtension, .sync, .none, .signIn,
            .relayConsent, .certificate, .none,
            .sync, .retryRegistration, .retryRemoval,
        ])
        XCTAssertEqual(models.map(\.tone), [
            .idle, .busy, .warning, .ok, .idle, .warning,
            .warning, .warning, .busy,
            .error, .error, .error,
        ])
    }

    func testH45MenuTitleAndDetailsAreTheStatusLines() {
        let rate = TrafficRate(up: 340_000, down: 1_200_000)
        let model = MenuModel(state: .running(lastSync: nil), route: .lanIp, menuIsOpen: true, trafficRate: rate)
        XCTAssertEqual(model.title, "已連線")
        XCTAssertEqual(model.details, ["連線方式：區域網路直連", "下載：1.2 MB/s　上傳：340 KB/s"])
    }

    func testH46AccountPaneOfEveryState() {
        XCTAssertEqual(Self.states.map { AccountPane(state: $0, needsOtp: false) }, [
            .signIn(reauthenticate: false), .signedIn, .signedIn, .signedIn, .signedIn, .signIn(reauthenticate: true),
            .relayConsent, .certificate(expected: "E", actual: "A"), .signingOut,
            .signedIn, .signedIn, .signIn(reauthenticate: false),
        ])
    }

    func testH46OtpReplacesTheSignInForm() {
        XCTAssertEqual(AccountPane(state: .signedOut, needsOtp: true), .otp)
        XCTAssertEqual(AccountPane(state: .needsSignIn, needsOtp: true), .otp)
        XCTAssertEqual(AccountPane(state: .running(lastSync: nil), needsOtp: true), .signedIn)
    }

    func testH46AccountSummaryShowsTheAccountAndTheTarget() async {
        let h = Harness()
        XCTAssertNil(h.controller.accountSummary)

        await h.signedIn()
        XCTAssertEqual(h.controller.accountSummary, AccountSummary(account: "tester", target: "qc"))

        await h.controller.signOut()
        XCTAssertNil(h.controller.accountSummary)
    }

    func testH46TargetDisplayName() {
        XCTAssertEqual(ConnectTarget.quickConnect(id: "my-id").displayName, "my-id")
        XCTAssertEqual(ConnectTarget.direct(host: "nas.example", port: 5001, trustedSha256: nil).displayName, "nas.example:5001")
    }

    func testH47ExtensionStatusOfEveryState() {
        XCTAssertEqual(Self.states.map(ExtensionStatus.init), [
            .signedOut, .preparing, .needsEnable, .running, .running, .running,
            .running, .running, .signedOut,
            .running, .failed, .signedOut,
        ])
    }

    func testH47RouteNameIsTheStatusLineWithoutItsLabel() {
        XCTAssertEqual(ConnectionRoute.lanIp.name, "區域網路直連")
        XCTAssertEqual(ConnectionRoute.relay.statusLine, "連線方式：Synology 中繼")
    }

    func testH45StatusTitleOfEveryState() {
        let titles = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil).title }
        XCTAssertEqual(titles, [
            "尚未登入", "正在設定", "需要啟用延伸功能", "已連線", "離線", "請重新登入",
            "需要你的同意", "憑證需要確認", "正在登出",
            "無法連線", "無法完成設定", "無法完成登出",
        ])
    }

    func testH45ControllerMenuModelCarriesTheRouteAndTheRate() async {
        let h = Harness()
        h.core.pollResults = [.success(summary(route: .lanIp))]
        await h.signedIn()
        h.controller.menuOpened()
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 1)

        let model = h.controller.menuModel
        XCTAssertEqual(model.body, .sync)
        XCTAssertEqual(model.details, ["連線方式：區域網路直連", "下載：2.5 MB/s　上傳：500 KB/s"])
        XCTAssertEqual(model.details, Array(h.controller.statusLines.dropFirst()))
    }

    func testH46RemoveFailedWithOtpShowsTheOtpPane() {
        XCTAssertEqual(AccountPane(state: .error(.removeFailed(recoveries: 1, waited: 2)), needsOtp: true), .otp)
    }

    func testH46ControllerAccountPaneFollowsTheState() async {
        let h = Harness()
        XCTAssertEqual(h.controller.accountPane, .signIn(reauthenticate: false))
        await h.signedIn()
        XCTAssertEqual(h.controller.accountPane, .signedIn)
    }

    func testH46Headline() {
        func headline(_ pane: AccountPane, hasAccount: Bool, isSigningIn: Bool = false) -> String {
            AccountHeadline(pane: pane, hasAccount: hasAccount, isSigningIn: isSigningIn).title
        }
        XCTAssertEqual(headline(.signedIn, hasAccount: true), "已登入")
        XCTAssertEqual(headline(.signingOut, hasAccount: true), "正在登出")
        XCTAssertEqual(headline(.signIn(reauthenticate: false), hasAccount: false), "尚未登入")
        XCTAssertEqual(headline(.signIn(reauthenticate: false), hasAccount: false, isSigningIn: true), "正在登入")
        XCTAssertEqual(headline(.signIn(reauthenticate: true), hasAccount: true), "需要處理")
        XCTAssertEqual(headline(.certificate(expected: "E", actual: "A"), hasAccount: true), "需要處理")
        XCTAssertEqual(headline(.certificate(expected: nil, actual: "A"), hasAccount: false), "尚未登入")
        XCTAssertEqual(headline(.relayConsent, hasAccount: true), "需要處理")
        XCTAssertEqual(AccountHeadline(pane: .relayConsent, hasAccount: true, isSigningIn: false).tone, .warning)
    }

    func testH47ExtensionStatusTitles() {
        let all: [ExtensionStatus] = [.running, .needsEnable, .preparing, .failed, .signedOut]
        XCTAssertEqual(all.map(\.title), ["執行中", "需要啟用", "正在設定", "無法完成設定", "未登入"])
    }
}
