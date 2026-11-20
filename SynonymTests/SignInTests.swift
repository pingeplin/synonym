import Shared
import XCTest

@MainActor
final class SignInTests: XCTestCase {
    private let address = SignInForm(target: .address("nas.local"), account: "tester", password: "pw")

    func testH1SignInWritesTheAccountPollsThenRegisters() async {
        let h = Harness()
        h.core.pollDuration = 3

        h.launch { await h.controller.signIn(Harness.form) }
        await h.clock.advance(to: 10)

        XCTAssertEqual(h.factory.configs.first?.target, .quickConnect(id: "qc"))
        XCTAssertTrue(h.log.contains(inOrder: ["signIn", "saveSecrets", "pollOnce", "add(synonym,\(Identifiers.domainDisplayName))"]))
        XCTAssertTrue(h.log.contains(inOrder: ["signIn", "saveConfig", "pollOnce", "add(synonym,\(Identifiers.domainDisplayName))"]))
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(3)))
    }

    func testH2OtpWithTrustedDeviceStoresTheDeviceToken() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired), .success(SignInResult(deviceName: "Synonym", did: "did-1"))]

        await h.controller.signIn(Harness.form)
        let asked = h.controller.needsOtp
        await h.controller.submitOtp("123456", trustDevice: true)
        await h.clock.settle()

        XCTAssertTrue(asked)
        XCTAssertEqual(h.core.signInOtps, [nil, "123456"])
        XCTAssertEqual(h.accounts.secrets["tester"], Secrets(password: "pw", deviceName: "Synonym", did: "did-1"))
    }

    func testH2OtpWithoutTrustStoresOnlyThePassword() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired), .success(SignInResult(deviceName: "Synonym", did: "did-1"))]

        await h.controller.signIn(Harness.form)
        await h.controller.submitOtp("123456", trustDevice: false)
        await h.clock.settle()

        XCTAssertEqual(h.accounts.secrets["tester"], Secrets(password: "pw", deviceName: nil, did: nil))
    }

    func testH2RejectedOtpWritesNothing() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired), .failure(CoreError.OtpInvalid)]

        await h.controller.signIn(Harness.form)
        await h.controller.submitOtp("000000", trustDevice: true)

        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testH23FingerprintIsShownInPairs() {
        XCTAssertEqual(formatFingerprint("abCD12"), "ab:CD:12")
        let shown = formatFingerprint(Harness.sha)
        XCTAssertEqual(shown.split(separator: ":").count, 32)
        XCTAssertEqual(shown.replacingOccurrences(of: ":", with: ""), Harness.sha)
    }

    func testH23TrustingTheCertificateSignsInWithThePin() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha))]

        await h.controller.signIn(address)
        let asked = h.controller.state
        let actions = h.controller.certificateActions
        await h.controller.trustCertificate()
        await h.clock.settle()

        XCTAssertEqual(asked, .needsCertificateTrust(expected: nil, actual: Harness.sha))
        XCTAssertEqual(actions, [.trust, .cancel])
        XCTAssertEqual(h.factory.configs.map(\.target), [
            .direct(host: "nas.local", port: 5001, trustedSha256: nil),
            .direct(host: "nas.local", port: 5001, trustedSha256: Harness.sha),
        ])
        XCTAssertEqual(h.core.signInOtps.count, 2)
        XCTAssertEqual(h.accounts.config?.target, .direct(host: "nas.local", port: 5001, trustedSha256: Harness.sha))
    }

    func testH23FailedSignInAfterTrustWritesNothing() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha)), .failure(CoreError.NotAuthenticated)]

        await h.controller.signIn(address)
        await h.controller.trustCertificate()

        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testH23CancelGoesBackAndWritesNothing() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha))]

        await h.controller.signIn(address)
        h.controller.cancelSignInPrompt()

        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
    }

    func testH25FailedSignInLeavesNoData() async {
        let errors: [CoreError] = [.NotAuthenticated, .OtpInvalid, .ServerUnreachable(detail: "x"), .Api(code: 400, api: "SYNO.API.Auth")]
        for error in errors {
            let h = Harness()
            h.core.signInResults = [.failure(error)]

            await h.controller.signIn(Harness.form)
            await h.clock.settle()

            XCTAssertTrue(h.accounts.savedSecrets.isEmpty, "\(error)")
            XCTAssertTrue(h.accounts.savedConfigs.isEmpty, "\(error)")
            XCTAssertEqual(h.log.count("pollOnce"), 0, "\(error)")
            XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 0, "\(error)")
            XCTAssertEqual(h.controller.state, .signedOut, "\(error)")
            XCTAssertFalse(h.controller.signInError?.isEmpty ?? true, "\(error)")
        }
    }

    func testH26ChangedPasswordAsksToSignInAgainAndKeepsTheDomain() async {
        for error in [CoreError.NotAuthenticated, .OtpRequired, .OtpInvalid] {
            let h = Harness()
            await h.signedIn()
            h.core.pollResults = [.failure(error)]

            await h.clock.advance(to: 30)
            let state = h.controller.state
            await h.clock.advance(to: 150)
            let polls = h.core.pollStarts

            await h.controller.signIn(SignInForm(target: .quickConnect("qc"), account: "tester", password: "new-pw"))
            await h.clock.settle()

            XCTAssertEqual(state, .needsSignIn, "\(error)")
            XCTAssertEqual(polls, [0, 30], "\(error)")
            XCTAssertEqual(h.accounts.secrets["tester"]?.password, "new-pw", "\(error)")
            XCTAssertEqual(h.log.count("remove(synonym)"), 0, "\(error)")
            XCTAssertEqual(h.core.pollStarts, [0, 30, 150], "\(error)")
            XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 2, "\(error)")
            XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(150)), "\(error)")
        }
    }

    func testH28AddressWithoutPortUses5001() async {
        let h = Harness()

        await h.controller.signIn(address)

        XCTAssertEqual(h.factory.configs.first?.target, .direct(host: "nas.local", port: 5001, trustedSha256: nil))
    }

    func testH28AddressWithPortUsesIt() async {
        let h = Harness()

        await h.controller.signIn(SignInForm(target: .address("nas.local:8443"), account: "tester", password: "pw"))

        XCTAssertEqual(h.factory.configs.first?.target, .direct(host: "nas.local", port: 8443, trustedSha256: nil))
    }

    func testH28InvalidFormsShowFieldErrorsAndCallNothing() async {
        let forms = [
            SignInForm(target: .address("nas.local:0"), account: "tester", password: "pw"),
            SignInForm(target: .address("nas.local:70000"), account: "tester", password: "pw"),
            SignInForm(target: .address("nas.local:abc"), account: "tester", password: "pw"),
            SignInForm(target: .address(""), account: "tester", password: "pw"),
            SignInForm(target: .address("nas.local"), account: "  ", password: "pw"),
            SignInForm(target: .address("nas.local"), account: "tester", password: ""),
            SignInForm(target: .quickConnect("   "), account: "tester", password: "pw"),
        ]
        for form in forms {
            let h = Harness()

            await h.controller.signIn(form)

            XCTAssertFalse(h.controller.fieldErrors.isEmpty, "\(form)")
            XCTAssertEqual(h.log.count("make"), 0, "\(form)")
            XCTAssertEqual(h.log.count("signIn"), 0, "\(form)")
        }
    }

    func testH33RelayConsentDuringSignInSignsInAgainWithTheAnswer() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.RelayConsentRequired)]

        await h.controller.signIn(Harness.form)
        let asked = h.controller.state
        await h.controller.answerRelay(allow: true)
        await h.clock.settle()

        XCTAssertEqual(asked, .needsRelayConsent)
        XCTAssertEqual(h.factory.configs.map(\.relayPolicy), [.ask, .allow])
        XCTAssertEqual(h.core.signInOtps.count, 2)
        XCTAssertEqual(h.accounts.config?.relayChoice, .allow)
    }

    func testH33FailedSignInAfterConsentWritesNothing() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.RelayConsentRequired), .failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.controller.signIn(Harness.form)
        await h.controller.answerRelay(allow: true)

        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
    }

    func testH37NoRegistrationBeforeTheFirstSuccessfulPoll() async {
        let h = Harness()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]

        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        let state = h.controller.state
        let adds = h.log.count("add(synonym,\(Identifiers.domainDisplayName))")
        await h.clock.advance(to: 30)

        XCTAssertEqual(state, .error(.unreachable))
        XCTAssertEqual(adds, 0)
        XCTAssertNotNil(h.accounts.config)
        XCTAssertNotNil(h.accounts.secrets["tester"])
        XCTAssertEqual(h.log.count("add(synonym,\(Identifiers.domainDisplayName))"), 1)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
    }

    func testH41LoginItemFollowsSignInSignOutAndTheSetting() async {
        let h = Harness()

        await h.signedIn()
        let afterSignIn = (h.log.count("loginItem.register"), h.log.count("loginItem.unregister"))
        h.controller.setLaunchAtLogin(false)
        h.controller.setLaunchAtLogin(true)
        let afterToggle = (h.log.count("loginItem.register"), h.log.count("loginItem.unregister"))
        await h.controller.signOut()

        XCTAssertEqual(afterSignIn.0, 1)
        XCTAssertEqual(afterSignIn.1, 0)
        XCTAssertEqual(afterToggle.0, 2)
        XCTAssertEqual(afterToggle.1, 1)
        XCTAssertEqual(h.log.count("loginItem.unregister"), 2)
    }

    func testFirstSignInIsRegisteringUntilTheDomainIsReady() async {
        let h = Harness()

        await h.signedIn()

        XCTAssertEqual(Array(h.states.dropFirst()), [.registering, .running(lastSync: h.clock.date(0))])
    }

    func testOtherFirstPollErrorsKeepRegisteringAndPolling() async {
        let h = Harness()
        h.core.pollResults = [.failure(CoreError.Api(code: 1002, api: "SYNO.SynologyDrive.Files"))]

        await h.signedIn()
        let state = h.controller.state
        let adds = h.log.count("add(synonym,\(Identifiers.domainDisplayName))")
        await h.clock.advance(to: 30)

        XCTAssertEqual(state, .registering)
        XCTAssertEqual(adds, 0)
        XCTAssertEqual(h.core.pollStarts, [0, 30])
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(30)))
    }

    func testFailedConfigWriteRemovesTheSavedSecrets() async {
        let h = Harness()
        h.accounts.saveConfigError = FakeFailure()

        await h.controller.signIn(Harness.form)

        XCTAssertEqual(h.accounts.savedSecrets.count, 1)
        XCTAssertTrue(h.accounts.secrets.isEmpty)
        XCTAssertNil(h.accounts.config)
        XCTAssertEqual(h.log.count("pollOnce"), 0)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    private func needsSignInWithPin(_ h: Harness) async {
        h.storeAccount(target: .direct(host: "nas.local", port: 5001, trustedSha256: Harness.sha))
        await h.controller.start().value
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
    }

    func testSigningInAgainKeepsTheTrustedCertificate() async {
        let h = Harness()
        await needsSignInWithPin(h)

        await h.controller.signIn(address)
        await h.clock.settle()

        XCTAssertEqual(h.factory.configs.last?.target, .direct(host: "nas.local", port: 5001, trustedSha256: Harness.sha))
        XCTAssertEqual(h.accounts.config?.target, .direct(host: "nas.local", port: 5001, trustedSha256: Harness.sha))
    }

    func testSigningInAgainToAnotherPortDropsThePin() async {
        let h = Harness()
        await needsSignInWithPin(h)

        await h.controller.signIn(SignInForm(target: .address("nas.local:5002"), account: "tester", password: "pw"))

        XCTAssertEqual(h.factory.configs.last?.target, .direct(host: "nas.local", port: 5002, trustedSha256: nil))
    }

    func testChangedCertificateOnSignInAgainShowsTheOldFingerprint() async {
        let h = Harness()
        await needsSignInWithPin(h)
        h.core.signInResults = [.failure(CoreError.CertificateChanged(expected: Harness.sha, actual: Harness.otherSha))]

        await h.controller.signIn(address)
        let asked = h.controller.state
        let actions = h.controller.certificateActions
        h.controller.cancelSignInPrompt()

        XCTAssertEqual(asked, .needsCertificateTrust(expected: Harness.sha, actual: Harness.otherSha))
        XCTAssertEqual(actions, [.trust, .cancel])
        XCTAssertEqual(h.controller.state, .needsSignIn)
    }
}
