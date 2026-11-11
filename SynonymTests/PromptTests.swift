import Shared
import XCTest

@MainActor
final class PromptTests: XCTestCase {
    private let address = SignInForm(target: .address("nas.local"), account: "tester", password: "pw")

    func testH21RelayConsentFromPollingStopsPolling() async {
        let h = Harness()
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]

        await h.clock.advance(to: 30)
        let asked = h.controller.state
        await h.clock.advance(to: 150)

        XCTAssertEqual(asked, .needsRelayConsent)
        XCTAssertEqual(h.core.pollStarts, [0, 30])
    }

    func testH21AllowingTheRelaySignalsAndPollsAtOnce() async {
        let h = Harness()
        await h.signedIn()
        let signalsAtSignIn = h.log.count("signalWorkingSet(synonym)")
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]
        await h.clock.advance(to: 30)
        await h.clock.advance(to: 40)
        let clears = h.log.count("clearPendingAttention")

        await h.controller.answerRelay(allow: true)

        XCTAssertEqual(h.accounts.config?.relayChoice, .allow)
        XCTAssertEqual(h.core.relayPolicies, [.allow])
        XCTAssertEqual(h.log.count("clearPendingAttention"), clears + 1)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn, 1)
        XCTAssertEqual(h.core.pollStarts, [0, 30, 40])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(40)))
    }

    func testH21DenyingTheRelayPollsWithoutSignalling() async {
        let h = Harness()
        await h.signedIn()
        let signalsAtSignIn = h.log.count("signalWorkingSet(synonym)")
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired), .failure(CoreError.ServerUnreachable(detail: "relay only"))]
        await h.clock.advance(to: 40)
        let clears = h.log.count("clearPendingAttention")

        await h.controller.answerRelay(allow: false)
        let state = h.controller.state
        await h.clock.advance(to: 70)

        XCTAssertEqual(h.accounts.config?.relayChoice, .deny)
        XCTAssertEqual(h.core.relayPolicies, [.deny])
        XCTAssertEqual(h.log.count("clearPendingAttention"), clears + 1)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)") - signalsAtSignIn, 0)
        XCTAssertEqual(state, .error(.unreachable))
        XCTAssertEqual(h.core.pollStarts, [0, 30, 40, 70])
    }

    func testH22RelayConsentFromTheExtensionReplacesThePoll() async {
        let h = Harness()
        await h.signedIn()
        h.accounts.pendingAttention = .relayConsent

        await h.clock.advance(to: 30)

        XCTAssertEqual(h.controller.state, .needsRelayConsent)
        XCTAssertEqual(h.core.pollStarts, [0])
    }

    func testH24ChangedCertificateFromTheExtension() async {
        let h = Harness()
        await h.signedIn(form: address)
        h.accounts.pendingAttention = .certificateChanged(expected: Harness.sha, actual: Harness.otherSha)

        await h.clock.advance(to: 30)

        XCTAssertEqual(h.controller.state, .needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha))
        XCTAssertEqual(h.core.pollStarts, [0])
        XCTAssertEqual(h.controller.certificateActions, [.trust, .signOut])
    }

    func testH24TrustingTheNewCertificateRecreatesTheCoreAndPolls() async {
        let h = Harness()
        let renewed = h.another()
        h.factory.cores = [h.core, renewed]
        await h.signedIn(form: address)
        h.accounts.pendingAttention = .certificateChanged(expected: Harness.sha, actual: Harness.otherSha)
        await h.clock.advance(to: 30)

        await h.controller.trustCertificate()

        let pinned = ConnectTarget.direct(host: "nas.local", port: 5001, trustedSha256: Harness.otherSha)
        XCTAssertEqual(h.accounts.config?.target, pinned)
        XCTAssertNil(h.accounts.pendingAttention)
        XCTAssertEqual(h.factory.configs.last?.target, pinned)
        XCTAssertEqual(renewed.pollStarts, [30])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
    }

    func testH24SigningOutFromTheCertificatePrompt() async {
        let h = Harness()
        await h.signedIn(form: address)
        h.accounts.pendingAttention = .certificateChanged(expected: Harness.sha, actual: Harness.otherSha)
        await h.clock.advance(to: 30)

        await h.controller.signOut()

        XCTAssertTrue(h.log.contains(inOrder: [
            "shutdown", "userVisibleURL", "remove(synonym)", "domainIDs", "exists",
            "deleteSecrets", "deleteStoreFiles", "clearConfig", "clearPendingAttention",
        ]))
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testH24OtherCertificateSources() async {
        let untrusted = Harness()
        await untrusted.signedIn(form: address)
        untrusted.accounts.pendingAttention = .certificateUntrusted(sha256: Harness.sha)
        let changed = Harness()
        await changed.signedIn(form: address)
        changed.core.pollResults = [.failure(CoreError.CertificateChanged(expected: Harness.sha, actual: Harness.otherSha))]

        await untrusted.clock.advance(to: 30)
        await changed.clock.advance(to: 30)

        XCTAssertEqual(untrusted.controller.state, .needsCertificateTrust(expected: nil, actual: Harness.sha))
        XCTAssertEqual(changed.controller.state, .needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha))
    }

    func testH34RelayCanBeSetBackToAsk() async {
        let h = Harness()
        h.storeAccount(relayChoice: .allow)
        await h.controller.start().value

        h.controller.askBeforeRelay()

        XCTAssertEqual(h.accounts.config?.relayChoice, .ask)
        XCTAssertEqual(h.core.relayPolicies, [.ask])
    }

    func testH40QuickConnectCertificateErrorOffersRetryNotTrust() async {
        let h = Harness()
        let retried = h.another()
        h.factory.cores = [h.core, retried]
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.CertificateChanged(expected: Harness.sha, actual: Harness.otherSha))]
        await h.clock.advance(to: 30)
        let state = h.controller.state
        let actions = h.controller.certificateActions
        let saved = h.accounts.savedConfigs.count

        await h.controller.retryAfterCertificate()

        XCTAssertEqual(state, .needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha))
        XCTAssertEqual(actions, [.retry, .signOut])
        XCTAssertEqual(h.factory.configs.count, 2)
        XCTAssertEqual(h.factory.configs.last, h.factory.configs.first)
        XCTAssertEqual(retried.pollStarts, [30])
        XCTAssertEqual(h.accounts.savedConfigs.count, saved)
    }

    func testH40QuickConnectSignInOffersRetryAndCancel() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha))]

        await h.controller.signIn(Harness.form)

        XCTAssertEqual(h.controller.certificateActions, [.retry, .cancel])
    }
}
