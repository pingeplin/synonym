import Shared
import Security
import XCTest

@MainActor
final class RegistrationTests: XCTestCase {
    private let add = FakeDomains.addCall

    func testH8ProviderNotFoundIsRetriedAfterRemoving() async {
        let h = Harness()
        h.storeAccount()
        h.domains.addFailures = [-2001, -2001]

        h.controller.start()
        await h.clock.advance(to: 30)

        let calls = h.log.names.filter { $0 == add || $0 == "remove(synonym)" }
        XCTAssertEqual(calls, [add, "remove(synonym)", add, "remove(synonym)", add])
        XCTAssertEqual(h.log.times("remove(synonym)"), [5, 10])
        XCTAssertEqual(h.controller.lastRegisterReport, RegisterReport(retries: 2, waited: 10))
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
    }

    func testH9RegistrationGivesUpAfter120Seconds() async {
        let h = Harness()
        h.storeAccount()
        h.domains.addAlwaysFails = -2001

        h.controller.start()
        await h.clock.advance(to: 200)

        XCTAssertEqual(h.log.count(add), 25)
        XCTAssertEqual(h.log.times(add).last, 120)
        XCTAssertEqual(h.controller.state, .error(.registerFailed(retries: 24, waited: 120)))

        h.launch { await h.controller.retryRegistration() }
        await h.clock.settle()

        XCTAssertEqual(h.controller.state, .registering)
        XCTAssertEqual(h.log.count(add), 26)
    }

    func testH10UnreadableFolderIsCheckedAgainWithoutAdding() async {
        let h = Harness()
        h.storeAccount()
        h.probe.unlistableChecks = 3

        h.controller.start()
        await h.clock.advance(to: 14)
        let early = h.controller.state
        await h.clock.advance(to: 15)

        XCTAssertEqual(early, .registering)
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
        XCTAssertEqual(h.log.count("isListable"), 4)
        XCTAssertEqual(h.log.count(add), 1)
        XCTAssertEqual(h.controller.lastRegisterReport, RegisterReport(retries: 0, waited: 15))
    }

    func testH11DisabledDomainWaitsForTheUserWithoutAdding() async {
        let h = Harness()
        h.storeAccount()
        h.domains.enabled = false

        h.controller.start()
        await h.clock.advance(to: 7)
        let waiting = h.controller.state
        let signalsWhileWaiting = h.log.count("signalWorkingSet(synonym)")
        h.domains.enabled = true
        await h.clock.advance(to: 9)
        let beforeCheck = h.controller.state
        await h.clock.advance(to: 10)

        XCTAssertEqual(waiting, .needsEnable)
        XCTAssertEqual(signalsWhileWaiting, 0)
        XCTAssertEqual(beforeCheck, .needsEnable)
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
        XCTAssertEqual(h.log.count(add), 1)
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)"), 1)
    }

    func testH11BecomingActiveChecksAtOnce() async {
        let h = Harness()
        h.storeAccount()
        h.domains.enabled = false
        h.controller.start()
        await h.clock.advance(to: 1)
        let checks = h.log.count("isUserEnabled")

        h.events.send(.didBecomeActive)
        await h.clock.settle()

        XCTAssertEqual(h.clock.seconds, 1)
        XCTAssertEqual(h.log.count("isUserEnabled"), checks + 1)
        XCTAssertEqual(h.controller.state, .needsEnable)
    }

    func testH19SpikeDomainIsRemovedAfterRegistration() async {
        let h = Harness()
        h.storeAccount()
        h.domains.ids = [Identifiers.spikeDomainID, Identifiers.domainID]

        await h.controller.start().value

        XCTAssertEqual(h.log.count("deleteSpikeKeychainItem"), 1)
        XCTAssertEqual(h.log.count("remove(spike)"), 1)
        let registered = h.log.names.lastIndex(of: "isListable") ?? .max
        XCTAssertGreaterThan(h.log.index(of: "remove(spike)") ?? -1, registered)
    }

    func testH19NoSpikeDomainNoRemoval() async {
        let h = Harness()
        h.storeAccount()

        await h.controller.start().value

        XCTAssertEqual(h.log.count("remove(spike)"), 0)
    }

    func testH19FailedSpikeRemovalKeepsTheState() async {
        let h = Harness()
        h.storeAccount()
        h.domains.ids = [Identifiers.spikeDomainID, Identifiers.domainID]
        h.domains.stuckForRecoveries = .max

        h.controller.start()
        await h.clock.advance(to: 400)

        XCTAssertEqual(h.log.count("remove(spike)"), 3)
        XCTAssertTrue(h.hostLog.warnings.contains { $0.contains("spike") })
        guard case .running = h.controller.state else {
            return XCTFail("state \(h.controller.state)")
        }
    }

    func testH20StoredAccountRegistersOnEveryStart() async {
        let h = Harness()
        h.storeAccount()

        await h.controller.start().value

        XCTAssertEqual(h.log.count(add), 1)
        let afterStart = Array(h.states.dropFirst())
        XCTAssertEqual(afterStart.first, .registering)
        XCTAssertEqual(afterStart.last, .running(lastSync: nil))
        XCTAssertFalse(afterStart.contains(.signedOut))
    }

    func testH42RegisteredDomainIsAskedToListItsChangesOnce() async {
        let h = Harness()
        h.storeAccount()

        await h.controller.start().value

        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)"), 1)
        XCTAssertTrue(h.log.contains(inOrder: [add, "signalWorkingSet(synonym)"]))
    }

    func testH20MissingPasswordAsksToSignIn() async {
        let h = Harness()
        h.storeAccount()
        h.accounts.secrets = [:]

        await h.controller.start().value

        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertEqual(h.log.count(add), 0)
    }

    func testH20LockedKeychainWaitsForTheUnlockAndKeepsTheAccount() async {
        let h = Harness()
        h.storeAccount()
        let locked = KeychainError(status: errSecInteractionNotAllowed)
        h.accounts.loadSecretsErrors = [locked, locked]

        let started = h.controller.start()
        await h.clock.settle()
        let whileLocked = h.log.count(add)
        await h.clock.advance(to: 2 * HostController.lockedKeychainRetrySeconds)
        await started.value

        XCTAssertEqual(whileLocked, 0)
        XCTAssertEqual(h.log.count(add), 1)
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
        XCTAssertFalse(h.states.contains(.needsSignIn))
        XCTAssertEqual(h.log.count("updateSecretsAccessibility"), 1)
    }

    func testH20UnreadableKeychainAsksToSignInAndLogsTheStatus() async {
        let h = Harness()
        h.storeAccount()
        h.accounts.loadSecretsErrors = [KeychainError(status: errSecMissingEntitlement)]

        await h.controller.start().value

        XCTAssertEqual(h.controller.state, .needsSignIn)
        XCTAssertTrue(h.hostLog.warnings.contains("cannot read the keychain: KeychainError\(errSecMissingEntitlement)"))
    }

    func testH20NoAccountIsSignedOut() async {
        let h = Harness()

        await h.controller.start().value

        XCTAssertEqual(h.controller.state, .signedOut)
        XCTAssertEqual(h.log.count(add), 0)
    }

    func testH27OtherAddErrorsFailAtOnce() async {
        let h = Harness()
        h.storeAccount()
        h.domains.addFailures = [-1005]

        await h.controller.start().value

        XCTAssertEqual(h.log.count(add), 1)
        XCTAssertEqual(h.clock.seconds, 0)
        XCTAssertEqual(h.controller.state, .error(.registerFailed(retries: 0, waited: 0)))
        XCTAssertEqual(h.log.count("signalWorkingSet(synonym)"), 0)
    }

    func testH38MissingDomainPollsBeforeAdding() async {
        let h = Harness()
        h.storeAccount(domain: false)

        await h.controller.start().value

        let poll = h.log.index(of: "pollOnce")
        let added = h.log.index(of: add)
        XCTAssertNotNil(poll)
        XCTAssertNotNil(added)
        XCTAssertLessThan(poll ?? .max, added ?? .min)
    }

    func testH38ExistingDomainIsAddedWithoutPollingFirst() async {
        let h = Harness()
        h.storeAccount()

        await h.controller.start().value

        XCTAssertEqual(h.log.count(add), 1)
        XCTAssertEqual(h.log.count("pollOnce"), 0)
    }

    func testUnreadableEnableStateIsCheckedAgainNotTreatedAsDisabled() async {
        let h = Harness()
        h.storeAccount()
        h.domains.enabledFailures = 2

        h.controller.start()
        await h.clock.advance(to: 30)

        XCTAssertFalse(h.states.contains(.needsEnable))
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
        XCTAssertEqual(h.controller.lastRegisterReport, RegisterReport(retries: 0, waited: 10))
    }

    func testEnablingStartsANew120SecondLimit() async {
        let h = Harness()
        h.storeAccount()
        h.domains.enabled = false
        h.probe.unlistableChecks = 5

        h.controller.start()
        await h.clock.advance(to: 99)
        h.domains.enabled = true
        await h.clock.advance(to: 130)

        XCTAssertEqual(h.log.times("isListable"), [100, 105, 110, 115, 120, 125])
        XCTAssertEqual(h.controller.state, .running(lastSync: nil))
        XCTAssertEqual(h.controller.lastRegisterReport, RegisterReport(retries: 0, waited: 25))
    }
}
