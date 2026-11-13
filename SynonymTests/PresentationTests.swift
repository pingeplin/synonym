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
        let config = h.accounts.loadConfig()
        XCTAssertEqual(h.controller.accountSummary, config.map { AccountSummary(account: $0.account, target: $0.target.displayName) })
        XCTAssertNotNil(h.controller.accountSummary)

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
}
