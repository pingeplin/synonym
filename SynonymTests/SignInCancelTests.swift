import Shared
import XCTest

/// Cancelling the code step or a running sign-in call (spec 2611.0007,
/// "Cancel at the OTP step discards the sign-in" and "Cancel stops a sign-in in progress").
@MainActor
final class SignInCancelTests: XCTestCase {
    private final class Moment {
        var seconds: Double?
    }

    private static let address = SignInForm(target: .address("nas.local"), account: "tester", password: "pw")
    private static let newPassword = SignInForm(target: .quickConnect("qc"), account: "tester", password: "new-pw")

    /// A sign-in whose `signIn` call takes 10 seconds and is cancelled at second 3. Returns at
    /// second 20, after the late `result` arrived.
    private func cancelledInFlight(_ result: Result<SignInResult, Error>, file: StaticString = #filePath, line: UInt = #line) async -> Harness {
        let h = Harness()
        h.core.signInDuration = 10
        h.core.signInResults = [result]
        let returned = Moment()

        h.launch {
            await h.controller.signIn(Harness.form)
            returned.seconds = h.clock.seconds
        }
        await h.clock.advance(to: 3)
        h.controller.cancelSignIn()
        await h.clock.advance(to: 9)

        XCTAssertEqual(returned.seconds, 3, file: file, line: line)
        XCTAssertEqual(h.controller.state, .signedOut, file: file, line: line)
        XCTAssertEqual(h.core.shutdowns, 0, file: file, line: line)

        await h.clock.advance(to: 20)

        XCTAssertEqual(h.log.times("shutdown"), [10], file: file, line: line)
        return h
    }

    /// A stored account whose poll failed with `NotAuthenticated` at second 30. The next sign-in
    /// gets `candidate`, not the polling core.
    private func needingSignIn(candidate: FakeCore, in h: Harness) async {
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
        h.factory.cores = [candidate]
    }

    // MARK: "Cancel at the OTP step discards the sign-in"

    func testCancelAtTheCodeStepGoesBackAndShutsTheCoreDown() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired)]
        await h.controller.signIn(Harness.form)
        let asked = h.controller.needsOtp

        h.controller.cancelSignIn()
        await h.clock.settle()

        XCTAssertTrue(asked)
        XCTAssertFalse(h.controller.needsOtp)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertNil(h.controller.signInError)
        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.core.shutdowns, 1)
    }

    func testCodeAfterCancelDoesNotSignIn() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired)]
        await h.controller.signIn(Harness.form)
        h.controller.cancelSignIn()

        await h.controller.submitOtp("123456", trustDevice: true)
        await h.clock.settle()

        XCTAssertEqual(h.core.signInOtps, [nil])
        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testCancelAtTheCodeStepOfANewSignInKeepsTheStoredAccount() async {
        let h = Harness()
        let candidate = h.another()
        await needingSignIn(candidate: candidate, in: h)
        let stored = h.accounts.config
        candidate.signInResults = [.failure(CoreError.OtpRequired)]
        await h.controller.signIn(Self.newPassword)
        let asked = h.controller.needsOtp

        h.controller.cancelSignIn()
        await h.clock.settle()

        XCTAssertTrue(asked)
        XCTAssertFalse(h.controller.needsOtp)
        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(candidate.shutdowns, 1)
        XCTAssertEqual(h.core.shutdowns, 0)
        XCTAssertEqual(h.accounts.config, stored)
        XCTAssertEqual(h.accounts.secrets["tester"]?.password, "pw")
        XCTAssertEqual(h.accounts.savedConfigs.count, 1)
        XCTAssertEqual(h.log.count("remove(synonym)"), 0)
    }

    // MARK: "Cancel stops a sign-in in progress"

    func testLateSuccessOfACancelledSignInWritesNothing() async {
        let h = await cancelledInFlight(.success(SignInResult(deviceName: "Synonym", did: "did-1")))

        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.log.count("pollOnce"), 0)
        XCTAssertEqual(h.log.count(FakeDomains.addCall), 0)
        XCTAssertEqual(h.log.count("loginItem.register"), 0)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testLateCodeRequestOfACancelledSignInDoesNotAskForACode() async {
        let h = await cancelledInFlight(.failure(CoreError.OtpRequired))

        XCTAssertFalse(h.controller.needsOtp)
        XCTAssertEqual(h.controller.accountPane, .signIn(reauthenticate: false))
    }

    func testLateFailureOfACancelledSignInShowsNoError() async {
        let h = await cancelledInFlight(.failure(CoreError.NotAuthenticated))

        XCTAssertNil(h.controller.signInError)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testLatePromptOfACancelledSignInDoesNotChangeTheState() async {
        for error in [CoreError.CertificateUntrusted(sha256: Harness.sha), .RelayConsentRequired] {
            let h = await cancelledInFlight(.failure(error))

            XCTAssertEqual(h.controller.state, .signedOut, "\(error)")
            XCTAssertEqual(h.states, [.signedOut], "\(error)")
        }
    }

    func testCancelWhileTheCodeIsCheckedWritesNothing() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.OtpRequired), .success(SignInResult(deviceName: "Synonym", did: "did-1"))]
        await h.controller.signIn(Harness.form)
        h.core.signInDuration = 10
        let returned = Moment()

        h.launch {
            await h.controller.submitOtp("123456", trustDevice: true)
            returned.seconds = h.clock.seconds
        }
        await h.clock.advance(to: 3)
        h.controller.cancelSignIn()
        await h.clock.advance(to: 9)
        let shutdownsBeforeTheResult = h.core.shutdowns
        await h.clock.advance(to: 20)

        XCTAssertEqual(returned.seconds, 3)
        XCTAssertEqual(h.core.signInOtps, [nil, "123456"])
        XCTAssertFalse(h.controller.needsOtp)
        XCTAssertEqual(shutdownsBeforeTheResult, 0)
        XCTAssertEqual(h.log.times("shutdown"), [10])
        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.controller.state, .signedOut)
    }

    func testSignInAfterCancelIsNotDisturbedByTheOldResult() async {
        let h = Harness()
        let second = h.another()
        h.factory.cores = [h.core, second]
        h.core.signInDuration = 10

        h.launch { await h.controller.signIn(Harness.form) }
        await h.clock.advance(to: 3)
        h.controller.cancelSignIn()
        await h.clock.advance(to: 4)
        await h.controller.signIn(Harness.form)
        await h.clock.settle()
        let afterSecond = h.controller.state
        await h.clock.advance(to: 20)

        XCTAssertEqual(afterSecond, .running(lastSync: h.clock.date(4)))
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(4)))
        XCTAssertEqual(h.accounts.savedSecrets.count, 1)
        XCTAssertEqual(h.accounts.savedConfigs.count, 1)
        XCTAssertEqual(h.core.shutdowns, 1)
        XCTAssertEqual(second.shutdowns, 0)
        XCTAssertEqual(second.pollStarts, [4])
        XCTAssertEqual(h.core.pollStarts, [])
    }

    func testCancelBetweenTheResultAndItsHandlingWritesNothing() async {
        let h = Harness()
        h.core.signInDuration = 10
        h.core.beforeSignInReturns = { Task { @MainActor in h.controller.cancelSignIn() } }

        h.launch { await h.controller.signIn(Harness.form) }
        await h.clock.advance(to: 20)

        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.log.count("pollOnce"), 0)
        XCTAssertEqual(h.log.count(FakeDomains.addCall), 0)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.log.times("shutdown"), [10])
    }

    func testCancelAfterTrustingACertificateGoesBackToTheStart() async {
        let h = Harness()
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha))]
        await h.controller.signIn(Self.address)
        h.core.signInDuration = 10

        h.launch { await h.controller.trustCertificate() }
        await h.clock.advance(to: 3)
        let whileRunning = h.controller.state
        h.controller.cancelSignIn()
        let afterCancel = h.controller.state
        await h.clock.advance(to: 20)

        XCTAssertEqual(whileRunning, .needsCertificateTrust(expected: nil, actual: Harness.sha))
        XCTAssertEqual(afterCancel, .signedOut)
        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertTrue(h.accounts.savedSecrets.isEmpty)
        XCTAssertTrue(h.accounts.savedConfigs.isEmpty)
        XCTAssertEqual(h.log.times("shutdown"), [10])
    }

    func testCancelledNewSignInKeepsTheStoredAccountAndThePollingCore() async {
        let h = Harness()
        let candidate = h.another()
        await needingSignIn(candidate: candidate, in: h)
        candidate.signInDuration = 10

        h.launch { await h.controller.signIn(Self.newPassword) }
        await h.clock.advance(to: 33)
        h.controller.cancelSignIn()
        await h.clock.advance(to: 60)

        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(h.accounts.secrets["tester"]?.password, "pw")
        XCTAssertEqual(h.accounts.savedConfigs.count, 1)
        XCTAssertEqual(candidate.shutdowns, 1)
        XCTAssertEqual(h.core.shutdowns, 0)
        XCTAssertEqual(h.core.pollStarts, [0, 30])
        XCTAssertEqual(candidate.pollStarts, [])
    }

    func testCancelWithoutASignInDoesNothing() async {
        let h = Harness()
        await h.signedIn()

        h.controller.cancelSignIn()
        await h.clock.advance(to: 30)

        XCTAssertEqual(h.states.last, .running(lastSync: h.clock.date(30)))
        XCTAssertFalse(h.states.dropFirst().contains(.signedOut))
        XCTAssertEqual(h.core.shutdowns, 0)
        XCTAssertEqual(h.core.pollStarts, [0, 30])
    }

    func testCancelDuringTheFirstPollDoesNothing() async {
        let h = Harness()
        h.core.pollDuration = 5

        h.launch { await h.controller.signIn(Harness.form) }
        await h.clock.advance(to: 2)
        let duringPoll = h.controller.state
        h.controller.cancelSignIn()
        let afterCancel = h.controller.state
        await h.clock.advance(to: 10)

        XCTAssertEqual(duringPoll, .registering)
        XCTAssertEqual(afterCancel, .registering)
        XCTAssertEqual(h.controller.state, .running(lastSync: h.clock.date(5)))
        XCTAssertEqual(h.accounts.config?.account, "tester")
        XCTAssertEqual(h.core.shutdowns, 0)
    }
}
