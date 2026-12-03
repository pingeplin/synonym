import Shared
import XCTest

/// Stands in for the notification centre of the system; records every call in order.
final class FakeNotificationCenter: NotificationDelivering, @unchecked Sendable {
    struct Delivery: Equatable {
        let identifier: String
        let title: String
        let body: String
    }

    /// nil: `requestAuthorization` waits for `answer`.
    var granted: Bool? = true
    var deliverError: Error?
    private(set) var calls: [String] = []
    private(set) var deliveries: [Delivery] = []
    private(set) var removed: [String] = []
    private var waiting: [CheckedContinuation<Bool, Never>] = []
    private var opened: (@MainActor (String) -> Void)?

    @MainActor
    func requestAuthorization() async -> Bool {
        calls.append("requestAuthorization")
        if let granted {
            return granted
        }
        return await withCheckedContinuation { waiting.append($0) }
    }

    @MainActor
    func answer(_ granted: Bool) {
        self.granted = granted
        waiting.forEach { $0.resume(returning: granted) }
        waiting = []
    }

    @MainActor
    func deliver(identifier: String, title: String, body: String) async throws {
        calls.append("deliver")
        if let deliverError {
            throw deliverError
        }
        deliveries.append(Delivery(identifier: identifier, title: title, body: body))
    }

    @MainActor
    func removeDelivered(identifier: String) async {
        calls.append("removeDelivered")
        removed.append(identifier)
    }

    func onOpen(_ handler: @escaping @MainActor (String) -> Void) {
        opened = handler
    }

    @MainActor
    func click(_ identifier: String) {
        opened?(identifier)
    }
}

@MainActor
final class NotificationTests: XCTestCase {
    private let address = SignInForm(target: .address("nas.local"), account: "tester", password: "pw")

    private func needingSignIn() async -> Harness {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
        return h
    }

    private func settle() async {
        for _ in 0..<200 {
            await Task.yield()
        }
    }

    // MARK: "Each notification kind has fixed text"

    func testEachNoticeHasItsTitleAndBody() {
        let texts = AttentionNotice.allCases.map { [$0.rawValue, $0.title, $0.body] }

        XCTAssertEqual(texts, [
            ["relayConsent", "需要你的同意", "無法直接連到 NAS。請打開設定，然後選擇是否使用 Synology 中繼。"],
            ["certificate", "憑證需要確認", "無法確認 NAS 的憑證。請打開設定，然後檢查憑證。"],
            ["signIn", "需要重新登入", "登入已過期。請打開設定，然後重新登入。"],
            ["enable", "需要啟用延伸功能", "請按選單列的 Synonym 圖示，然後依照說明啟用。"],
            ["registerFailed", "無法完成設定", "Finder 沒有加入 Synonym。請按選單列的 Synonym 圖示，然後重試。"],
        ])
    }

    func testEachAttentionStateHasItsNotice() {
        XCTAssertEqual(AttentionNotice(.needsRelayConsent), .relayConsent)
        XCTAssertEqual(AttentionNotice(.needsCertificateTrust(expected: nil, actual: Harness.sha)), .certificate)
        XCTAssertEqual(AttentionNotice(.needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha)), .certificate)
        XCTAssertEqual(AttentionNotice(.needsSignIn), .signIn)
        XCTAssertEqual(AttentionNotice(.needsEnable), .enable)
        XCTAssertEqual(AttentionNotice(.error(.registerFailed(retries: 24, waited: 120))), .registerFailed)
        let quiet: [HostState] = [
            .signedOut, .registering, .running(lastSync: nil), .offline, .signingOut,
            .error(.unreachable), .error(.removeFailed(recoveries: 2, waited: 360)),
        ]
        XCTAssertEqual(quiet.map { AttentionNotice($0) }, Array(repeating: nil, count: 7))
    }

    func testAChangedCertificatePostsTheCertificateNoticeOnce() async {
        let h = Harness()
        await h.signedIn(form: address)
        h.core.pollResults = [.failure(CoreError.CertificateChanged(expected: Harness.sha, actual: Harness.otherSha))]

        await h.clock.advance(to: 30)

        XCTAssertEqual(h.controller.state, .needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha))
        XCTAssertEqual(h.notifier.steps, [.post(.certificate)])
        XCTAssertEqual(h.notifier.steps.first.map(texts), ["憑證需要確認", "無法確認 NAS 的憑證。請打開設定，然後檢查憑證。"])
    }

    private func texts(_ step: NoticeStep) -> [String] {
        switch step {
        case .post(let notice), .withdraw(let notice): [notice.title, notice.body]
        }
    }

    // MARK: "Notice posts on entry and withdraws on exit"

    func testStepsCompareTheKindOfNotice() {
        let certificate = HostState.needsCertificateTrust(expected: nil, actual: Harness.sha)
        let otherCertificate = HostState.needsCertificateTrust(expected: nil, actual: Harness.otherSha)
        let failed = HostState.error(.registerFailed(retries: 0, waited: 0))
        let failedAgain = HostState.error(.registerFailed(retries: 24, waited: 120))

        XCTAssertEqual(AttentionNotice.steps(from: certificate, to: otherCertificate, menuIsOpen: false), [])
        XCTAssertEqual(AttentionNotice.steps(from: failed, to: failedAgain, menuIsOpen: false), [])
        XCTAssertEqual(AttentionNotice.steps(from: .needsSignIn, to: .needsSignIn, menuIsOpen: false), [])
        XCTAssertEqual(AttentionNotice.steps(from: .running(lastSync: nil), to: .offline, menuIsOpen: false), [])
        XCTAssertEqual(AttentionNotice.steps(from: .registering, to: .needsEnable, menuIsOpen: false), [.post(.enable)])
        XCTAssertEqual(AttentionNotice.steps(from: .needsEnable, to: .registering, menuIsOpen: false), [.withdraw(.enable)])
        XCTAssertEqual(
            AttentionNotice.steps(from: .needsSignIn, to: certificate, menuIsOpen: false),
            [.withdraw(.signIn), .post(.certificate)]
        )
        XCTAssertEqual(AttentionNotice.steps(from: .needsSignIn, to: certificate, menuIsOpen: true), [.withdraw(.signIn)])
        XCTAssertEqual(AttentionNotice.steps(from: .registering, to: .needsEnable, menuIsOpen: true), [])
    }

    func testRelayConsentPostsOnEntryWithdrawsOnExitAndPostsAgain() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]

        await h.clock.advance(to: 30)
        let entered = h.notifier.steps
        await h.controller.answerRelay(allow: true)
        let answered = h.notifier.steps
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]
        await h.clock.advance(to: 60)

        XCTAssertEqual(entered, [.post(.relayConsent)])
        XCTAssertEqual(answered, [.post(.relayConsent), .withdraw(.relayConsent)])
        XCTAssertEqual(h.notifier.steps, [.post(.relayConsent), .withdraw(.relayConsent), .post(.relayConsent)])
    }

    func testAFailedSignInAgainDoesNotPostAgain() async {
        let h = await needingSignIn()
        h.core.signInResults = [.failure(CoreError.NotAuthenticated)]

        await h.controller.signIn(Harness.form)

        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(h.notifier.steps, [.post(.signIn)])
    }

    func testAnotherAttentionStateWithdrawsThenPosts() async {
        let h = await needingSignIn()
        h.core.signInResults = [.failure(CoreError.RelayConsentRequired)]

        await h.controller.signIn(Harness.form)

        XCTAssertEqual(h.controller.state, .needsRelayConsent)
        XCTAssertEqual(h.notifier.steps, [.post(.signIn), .withdraw(.signIn), .post(.relayConsent)])
    }

    func testADisabledExtensionPostsUntilItIsEnabled() async {
        let h = Harness()
        h.domains.enabled = false

        await h.signedIn()
        let disabled = h.notifier.steps
        h.domains.enabled = true
        await h.clock.advance(to: 5)

        XCTAssertEqual(disabled, [.post(.enable)])
        XCTAssertNotNil(h.running)
        XCTAssertEqual(h.notifier.steps, [.post(.enable), .withdraw(.enable)])
    }

    func testAFailedRegistrationPostsUntilTheRetry() async {
        let h = Harness()
        h.domains.addFailures = [-1005]

        await h.signedIn()
        let failed = h.notifier.steps
        await h.controller.retryRegistration()

        XCTAssertEqual(failed, [.post(.registerFailed)])
        XCTAssertNotNil(h.running)
        XCTAssertEqual(h.notifier.steps, [.post(.registerFailed), .withdraw(.registerFailed)])
    }

    func testSignOutWithdrawsWithoutANewPost() async {
        let h = await needingSignIn()

        await h.controller.signOut()

        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.notifier.steps, [.post(.signIn), .withdraw(.signIn)])
    }

    func testStatesThatNeedNoActionAreQuiet() async {
        let h = Harness()
        await h.signedIn()

        h.controller.networkChanged(false)
        let offline = h.controller.state
        h.controller.networkChanged(true)
        await h.clock.settle()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "down"))]
        await h.clock.advance(to: 30)
        let unreachable = h.controller.state
        await h.controller.signOut()

        XCTAssertEqual(offline, .offline)
        XCTAssertEqual(unreachable, .error(.unreachable))
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.notifier.steps, [])
    }

    // MARK: "Launch notifies for states that need attention"

    func testLaunchWithoutAnAccountIsQuiet() async {
        let h = Harness()

        await h.controller.start().value

        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.notifier.steps, [])
    }

    func testLaunchWithoutThePasswordPosts() async {
        let h = Harness()
        h.accounts.config = AccountConfig(target: .quickConnect(id: "qc"), account: "tester", relayChoice: .ask)

        await h.controller.start().value

        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(h.notifier.steps, [.post(.signIn)])
    }

    func testStoredAttentionPostsAtTheFirstPollAfterLaunch() async {
        let h = Harness()
        h.storeAccount()
        h.accounts.pendingAttention = .relayConsent

        await h.controller.start().value
        await h.clock.settle()
        let registered = h.notifier.steps
        let running = h.running
        await h.clock.advance(to: 30)

        XCTAssertNotNil(running)
        XCTAssertEqual(registered, [])
        XCTAssertEqual(h.controller.state, .needsRelayConsent)
        XCTAssertEqual(h.notifier.steps, [.post(.relayConsent)])
    }

    // MARK: "Notifications skip command-line mode and open menu"

    func testCommandLineModeNeitherPostsNorWithdraws() async {
        let h = Harness(mode: .commandLine)
        h.domains.enabled = false

        await h.controller.signIn(Harness.form)
        let disabled = h.controller.state
        await h.controller.signOut()

        XCTAssertEqual(disabled, .needsEnable)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.notifier.steps, [])
    }

    func testAnOpenMenuSkipsThePostButNotTheWithdrawal() async {
        let h = Harness()
        await h.signedIn()
        h.controller.menuOpened()
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]

        await h.clock.advance(to: 30)
        let asked = h.controller.state
        let whileOpen = h.notifier.steps
        h.controller.menuClosed()
        let afterClosing = h.notifier.steps
        await h.controller.answerRelay(allow: false)

        XCTAssertEqual(asked, .needsRelayConsent)
        XCTAssertEqual(whileOpen, [])
        XCTAssertEqual(afterClosing, [])
        XCTAssertEqual(h.notifier.steps, [.withdraw(.relayConsent)])
    }

    func testAnOpenMenuStillWithdraws() async {
        let h = await needingSignIn()
        h.controller.menuOpened()

        await h.controller.signOut()

        XCTAssertEqual(h.notifier.steps, [.post(.signIn), .withdraw(.signIn)])
    }

    // MARK: "Clicking a notification selects the settings tab"

    func testEachNoticeSelectsItsSettingsTab() {
        XCTAssertEqual(AttentionNotice.allCases.map(\.settingsTab), [.account, .account, .account, .advanced, .advanced])
    }

    func testIdentifiers() {
        XCTAssertEqual(
            AttentionNotice.allCases.map(\.identifier),
            ["attention.relayConsent", "attention.certificate", "attention.signIn", "attention.enable", "attention.registerFailed"]
        )
    }

    func testAClickReportsTheNotice() {
        let center = FakeNotificationCenter()
        let notifier = SystemNotifier(center: center, log: FakeHostLog())
        var opened: [AttentionNotice] = []
        notifier.onOpen { opened.append($0) }

        center.click("attention.enable")
        center.click("other")
        center.click("enable")
        center.click("attention.signIn")

        XCTAssertEqual(opened, [.enable, .signIn])
    }

    // MARK: "Notifier asks permission and keeps the order"

    func testThePostAsksForAuthorizationFirst() async {
        let center = FakeNotificationCenter()
        let notifier = SystemNotifier(center: center, log: FakeHostLog())
        await settle()
        let beforePost = center.calls

        notifier.post(.signIn)
        await settle()

        XCTAssertEqual(beforePost, [])
        XCTAssertEqual(center.calls, ["requestAuthorization", "deliver"])
        XCTAssertEqual(center.deliveries, [
            .init(identifier: "attention.signIn", title: "需要重新登入", body: "登入已過期。請打開設定，然後重新登入。"),
        ])
    }

    func testADenialPostsNothingAndLogsOnce() async {
        let center = FakeNotificationCenter()
        center.granted = false
        let log = FakeHostLog()
        let notifier = SystemNotifier(center: center, log: log)

        notifier.post(.signIn)
        notifier.post(.enable)
        await settle()

        XCTAssertEqual(center.calls, ["requestAuthorization", "requestAuthorization"])
        XCTAssertEqual(center.deliveries, [])
        XCTAssertEqual(log.infos.filter { $0.contains("notifications") }.count, 1)
    }

    func testALaterGrantPosts() async {
        let center = FakeNotificationCenter()
        center.granted = false
        let notifier = SystemNotifier(center: center, log: FakeHostLog())
        notifier.post(.signIn)
        await settle()

        center.granted = true
        notifier.post(.enable)
        await settle()

        XCTAssertEqual(center.deliveries.map(\.identifier), ["attention.enable"])
    }

    func testAWithdrawalRemovesWithoutAuthorization() async {
        let center = FakeNotificationCenter()
        let notifier = SystemNotifier(center: center, log: FakeHostLog())

        notifier.withdraw(.signIn)
        await settle()

        XCTAssertEqual(center.calls, ["removeDelivered"])
        XCTAssertEqual(center.removed, ["attention.signIn"])
    }

    func testAWithdrawalWaitsForThePostBeforeIt() async {
        let center = FakeNotificationCenter()
        center.granted = nil
        let notifier = SystemNotifier(center: center, log: FakeHostLog())

        notifier.post(.signIn)
        notifier.withdraw(.signIn)
        await settle()
        let whileAsking = center.calls
        center.answer(true)
        await settle()

        XCTAssertEqual(whileAsking, ["requestAuthorization"])
        XCTAssertEqual(center.calls, ["requestAuthorization", "deliver", "removeDelivered"])
    }

    func testAFailedDeliveryIsLoggedAndTheNextStepRuns() async {
        let center = FakeNotificationCenter()
        center.deliverError = FakeFailure()
        let log = FakeHostLog()
        let notifier = SystemNotifier(center: center, log: log)

        notifier.post(.signIn)
        notifier.withdraw(.signIn)
        await settle()

        XCTAssertEqual(log.warnings.count, 1)
        XCTAssertEqual(center.removed, ["attention.signIn"])
    }
}
