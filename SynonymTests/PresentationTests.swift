import Shared
import XCTest

/// How a state maps to the menu-bar mark, the menu and the Settings tabs (spec 2611.0007,
/// "Menu bar icon follows the state" to "Advanced and connection tabs show status text",
/// "Sign-in screen shows the right buttons", "Menu shows the reason for the state" and
/// "Menu offers Open Settings for failures", "Paused state shows in the menu and settings").
@MainActor
final class PresentationTests: XCTestCase {
    private static let states: [HostState] = [
        .signedOut, .registering, .needsEnable, .running(lastSync: nil), .offline, .needsSignIn,
        .needsRelayConsent, .needsCertificateTrust(expected: "E", actual: "A"), .signingOut,
        .error(.unreachable), .error(.registerFailed(retries: 1, waited: 2)), .error(.removeFailed(recoveries: 1, waited: 2)),
        .paused,
    ]

    func testMarkVariantOfEveryState() {
        let expected: [MarkVariant] = [
            .notReady, .notReady, .attention, .connected, .offline, .attention,
            .attention, .attention, .notReady,
            .offline, .attention, .attention,
            .paused,
        ]
        XCTAssertEqual(Self.states.map(MarkVariant.init), expected)
    }

    func testMenuBodyAndToneOfEveryState() {
        let models = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil) }
        XCTAssertEqual(models.map(\.body), [
            .signIn, .none, .enableExtension, .sync, .none, .signIn,
            .relayConsent, .certificate, .none,
            .sync, .retryRegistration, .retryRemoval,
            .resume,
        ])
        XCTAssertEqual(models.map(\.tone), [
            .idle, .busy, .warning, .ok, .idle, .warning,
            .warning, .warning, .busy,
            .error, .error, .error,
            .paused,
        ])
    }

    func testMenuTitleAndDetailsAreTheStatusLines() {
        let rate = TrafficRate(up: 340_000, down: 1_200_000)
        let model = MenuModel(state: .running(lastSync: nil), route: .lanIp, menuIsOpen: true, trafficRate: rate)
        XCTAssertEqual(model.title, "已連線")
        XCTAssertEqual(model.details, ["連線方式：區域網路直連", "下載：1.2 MB/s　上傳：340 KB/s"])
    }

    func testAccountPaneOfEveryState() {
        XCTAssertEqual(Self.states.map { AccountPane(state: $0, needsOtp: false) }, [
            .signIn(reauthenticate: false), .signedIn, .signedIn, .signedIn, .signedIn, .signIn(reauthenticate: true),
            .relayConsent, .certificate(expected: "E", actual: "A"), .signingOut,
            .signedIn, .signedIn, .signIn(reauthenticate: false),
            .signedIn,
        ])
    }

    func testOtpReplacesTheSignInForm() {
        XCTAssertEqual(AccountPane(state: .signedOut, needsOtp: true), .otp)
        XCTAssertEqual(AccountPane(state: .needsSignIn, needsOtp: true), .otp)
        XCTAssertEqual(AccountPane(state: .running(lastSync: nil), needsOtp: true), .signedIn)
    }

    func testAccountSummaryShowsTheAccountAndTheTarget() async {
        let h = Harness()
        XCTAssertNil(h.controller.accountSummary)

        await h.signedIn()
        XCTAssertEqual(h.controller.accountSummary, AccountSummary(account: "tester", target: "qc"))

        await h.controller.signOut()
        XCTAssertNil(h.controller.accountSummary)
    }

    func testTargetDisplayName() {
        XCTAssertEqual(ConnectTarget.quickConnect(id: "my-id").displayName, "my-id")
        XCTAssertEqual(ConnectTarget.direct(host: "nas.example", port: 5001, trustedSha256: nil).displayName, "nas.example:5001")
    }

    func testExtensionStatusOfEveryState() {
        XCTAssertEqual(Self.states.map(ExtensionStatus.init), [
            .signedOut, .preparing, .needsEnable, .running, .running, .running,
            .running, .running, .signedOut,
            .running, .failed, .signedOut,
            .paused,
        ])
    }

    func testRouteNameIsTheStatusLineWithoutItsLabel() {
        XCTAssertEqual(ConnectionRoute.lanIp.name, "區域網路直連")
        XCTAssertEqual(ConnectionRoute.relay.statusLine, "連線方式：Synology 中繼")
    }

    func testStatusTitleOfEveryState() {
        let titles = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil).title }
        XCTAssertEqual(titles, [
            "尚未登入", "正在設定", "需要啟用延伸功能", "已連線", "離線", "請重新登入",
            "需要你的同意", "憑證需要確認", "正在登出",
            "無法連線", "無法完成設定", "無法完成登出",
            "已暫停同步",
        ])
    }

    func testControllerMenuModelCarriesTheRouteAndTheRate() async {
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

    func testRemoveFailedWithOtpShowsTheOtpPane() {
        XCTAssertEqual(AccountPane(state: .error(.removeFailed(recoveries: 1, waited: 2)), needsOtp: true), .otp)
    }

    func testControllerAccountPaneFollowsTheState() async {
        let h = Harness()
        XCTAssertEqual(h.controller.accountPane, .signIn(reauthenticate: false))
        await h.signedIn()
        XCTAssertEqual(h.controller.accountPane, .signedIn)
    }

    func testHeadline() {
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

    func testSignInButtonsFromLeftToRight() {
        func titles(needsOtp: Bool, reauthenticate: Bool, busy: Bool) -> [String] {
            SignInAction.available(needsOtp: needsOtp, reauthenticate: reauthenticate, busy: busy).map(\.title)
        }
        XCTAssertEqual(titles(needsOtp: false, reauthenticate: false, busy: false), ["登入"])
        XCTAssertEqual(titles(needsOtp: false, reauthenticate: true, busy: false), ["登出", "登入"])
        XCTAssertEqual(titles(needsOtp: true, reauthenticate: false, busy: false), ["取消", "確認"])
        XCTAssertEqual(titles(needsOtp: true, reauthenticate: true, busy: false), ["登出", "取消", "確認"])
        XCTAssertEqual(titles(needsOtp: false, reauthenticate: false, busy: true), ["取消"])
        XCTAssertEqual(titles(needsOtp: true, reauthenticate: false, busy: true), ["取消"])
        XCTAssertEqual(titles(needsOtp: false, reauthenticate: true, busy: true), ["取消"])
    }

    func testOnlyConfirmAndSignInArePrimary() {
        let all: [SignInAction] = [.signOut, .cancel, .confirm, .signIn]
        XCTAssertEqual(all.map(\.isPrimary), [false, false, true, true])
    }

    func testMenuReasonOfEveryState() {
        let reasons = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil).reason }
        XCTAssertEqual(reasons, [
            nil, nil, nil, nil, "沒有網路。連上網路後會自動同步。", nil,
            nil, nil, nil,
            "連不到 NAS。網路恢復後會自動重試。",
            "重試了 1 次（2 秒），Finder 還是沒有加入 Synonym。",
            "重試了 1 次（2 秒），Finder 還是沒有移除 Synonym。",
            nil,
        ])
    }

    func testReasonUsesTheNumbersOfTheFailure() {
        func reason(_ failure: HostFailure) -> String? {
            MenuModel(state: .error(failure), route: nil, menuIsOpen: false, trafficRate: nil).reason
        }
        XCTAssertEqual(reason(.registerFailed(retries: 24, waited: 120)), "重試了 24 次（120 秒），Finder 還是沒有加入 Synonym。")
        XCTAssertEqual(reason(.registerFailed(retries: 0, waited: 120)), "等了 120 秒，Finder 還是沒有加入 Synonym。")
        XCTAssertEqual(reason(.registerFailed(retries: 0, waited: 0)), "Finder 沒有加入 Synonym。")
        XCTAssertEqual(reason(.removeFailed(recoveries: 2, waited: 360)), "重試了 2 次（360 秒），Finder 還是沒有移除 Synonym。")
        XCTAssertEqual(reason(.removeFailed(recoveries: 0, waited: 120)), "等了 120 秒，Finder 還是沒有移除 Synonym。")
        XCTAssertEqual(reason(.removeFailed(recoveries: 0, waited: 0)), "Finder 沒有移除 Synonym。")
    }

    func testReasonIsNotOneOfTheStatusLines() {
        let rate = TrafficRate(up: 340_000, down: 1_200_000)
        let model = MenuModel(state: .error(.unreachable), route: .lanIp, menuIsOpen: true, trafficRate: rate)
        XCTAssertEqual(model.title, "無法連線")
        XCTAssertEqual(model.reason, "連不到 NAS。網路恢復後會自動重試。")
        XCTAssertEqual(model.details, ["連線方式：區域網路直連", "下載：1.2 MB/s　上傳：340 KB/s"])
    }

    func testControllerMenuModelCarriesTheRegistrationNumbers() async {
        let h = Harness()
        await ScreenState.registerFailed.arrange(h)

        XCTAssertEqual(h.controller.state, .error(.registerFailed(retries: 24, waited: 120)))
        XCTAssertEqual(h.controller.menuModel.reason, "重試了 24 次（120 秒），Finder 還是沒有加入 Synonym。")
    }

    func testOnlyTheFailedStatesOfferTheAdvancedTab() {
        let shortcuts = Self.states.map { MenuModel(state: $0, route: nil, menuIsOpen: false, trafficRate: nil).settingsShortcut }
        XCTAssertEqual(shortcuts, [
            nil, nil, nil, nil, nil, nil,
            nil, nil, nil,
            nil, .advanced, .advanced,
            nil,
        ])
    }

    func testExtensionStatusTitles() {
        let all: [ExtensionStatus] = [.running, .needsEnable, .preparing, .failed, .signedOut, .paused]
        XCTAssertEqual(all.map(\.title), ["執行中", "需要啟用", "正在設定", "無法完成設定", "未登入", "已暫停"])
        XCTAssertEqual(all.map(\.tone), [.ok, .warning, .busy, .error, .idle, .paused])
    }

    func testPauseItemOfEveryState() {
        XCTAssertEqual(Self.states.map { SyncPauseAction($0)?.title }, [
            nil, nil, nil, "暫停同步", "暫停同步", nil,
            nil, nil, nil,
            "暫停同步", nil, nil,
            "繼續同步",
        ])
    }

    func testNoNoticeForThePausedState() {
        XCTAssertNil(AttentionNotice(.paused))
        XCTAssertEqual(AttentionNotice.steps(from: .running(lastSync: nil), to: .paused, menuIsOpen: false), [])
        XCTAssertEqual(AttentionNotice.steps(from: .paused, to: .running(lastSync: nil), menuIsOpen: false), [])
    }

    func testPausedMenuHasNoRouteAndNoRate() {
        let rate = TrafficRate(up: 340_000, down: 1_200_000)
        let model = MenuModel(state: .paused, route: .lanIp, menuIsOpen: true, trafficRate: rate)
        XCTAssertEqual(model.title, "已暫停同步")
        XCTAssertEqual(model.details, [])
    }

    func testPausedMarkSplitsTheBarInTwoStrokes() {
        func ends(_ path: CGPath) -> [CGPoint] {
            [path.boundingBoxOfPath.origin, CGPoint(x: path.boundingBoxOfPath.maxX, y: path.boundingBoxOfPath.maxY)]
        }
        let paused = MarkGeometry(.paused)
        XCTAssertEqual(paused.strokes.map(ends), [
            [CGPoint(x: 4, y: 17), CGPoint(x: 10, y: 17)],
            [CGPoint(x: 14, y: 17), CGPoint(x: 20, y: 17)],
        ])
        XCTAssertEqual(paused.tilde, MarkGeometry(.connected).tilde)
        XCTAssertEqual(paused.tildeDash, [])
        XCTAssertNil(paused.dot)
        XCTAssertEqual(MarkGeometry(.connected).strokes.map(ends), [[CGPoint(x: 4, y: 17), CGPoint(x: 20, y: 17)]])
        XCTAssertEqual(MarkGeometry(.attention).strokes.map(ends), [[CGPoint(x: 4, y: 17), CGPoint(x: 12.5, y: 17)]])
        XCTAssertEqual(MarkGeometry(.offline).strokes.count, 2)
    }
}
