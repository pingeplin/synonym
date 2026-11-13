import Shared

/// A named way to bring a `Harness` to one state of the host, for the screen renders.
struct ScreenState {
    let name: String
    let arrange: @MainActor (Harness) async -> Void

    private static let address = SignInForm(target: .address("nas.local"), account: "tester", password: "pw")

    static let signedOut = ScreenState(name: "signedOut") { _ in }

    /// Signed in on the LAN route, with the menu open and one traffic rate measured.
    static let running = ScreenState(name: "running") { h in
        h.core.pollResults = [.success(summary(route: .lanIp))]
        await h.signedIn()
        h.controller.menuOpened()
        h.traffic.current = TrafficTotals(up: 500_000, down: 2_500_000)
        await h.clock.advance(to: 1)
    }

    /// Signed in, and the user allowed the Synology relay.
    static let relayAllowed = ScreenState(name: "relayAllowed") { h in
        await needsRelayConsent.arrange(h)
        await h.controller.answerRelay(allow: true)
    }

    /// Signed in, with the storage row for one quota answer.
    static func storage(_ name: String, quotaMb: UInt64, usedMb: UInt64) -> ScreenState {
        ScreenState(name: "storage-\(name)") { h in
            h.core.quota = StorageQuota(quotaMb: quotaMb, usedMb: usedMb)
            h.core.pollResults = [.success(summary(route: .lanIp))]
            await h.signedIn()
        }
    }

    /// Signed in, then the user paused the sync.
    static let paused = ScreenState(name: "paused") { h in
        h.core.pollResults = [.success(summary(route: .lanIp))]
        await h.signedIn()
        await h.controller.pauseSync()
    }

    static let needsSignIn = ScreenState(name: "needsSignIn") { h in
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.NotAuthenticated)]
        await h.clock.advance(to: 30)
    }

    static let needsEnable = ScreenState(name: "needsEnable") { h in
        h.storeAccount()
        h.domains.enabled = false
        h.controller.start()
        await h.clock.advance(to: 7)
    }

    static let needsRelayConsent = ScreenState(name: "needsRelayConsent") { h in
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.RelayConsentRequired)]
        await h.clock.advance(to: 30)
    }

    /// The certificate of a signed-in address changed.
    static let needsCertificateTrust = ScreenState(name: "needsCertificateTrust") { h in
        await h.signedIn(form: address)
        h.accounts.pendingAttention = .certificateChanged(expected: Harness.sha, actual: Harness.otherSha)
        await h.clock.advance(to: 30)
    }

    static let registering = ScreenState(name: "registering") { h in
        h.storeAccount()
        h.probe.unlistableChecks = 3
        h.controller.start()
        await h.clock.advance(to: 5)
    }

    static let unreachable = ScreenState(name: "error-unreachable") { h in
        await h.signedIn()
        h.core.pollResults = [.failure(CoreError.ServerUnreachable(detail: "x"))]
        await h.clock.advance(to: 30)
    }

    static let registerFailed = ScreenState(name: "error-registerFailed") { h in
        h.storeAccount()
        h.domains.addAlwaysFails = -2001
        h.controller.start()
        await h.clock.advance(to: 200)
    }

    /// A sign-out whose domain stays in the list of `fileproviderd`.
    static let removeFailed = ScreenState(name: "error-removeFailed") { h in
        await h.signedIn()
        h.domains.stuckForRecoveries = .max
        h.launch { await h.controller.signOut() }
        await h.clock.advance(to: 400)
    }

    static let offline = ScreenState(name: "offline") { h in
        await h.signedIn()
        h.network.send(false)
        await h.clock.advance(to: 5)
    }

    static let otp = ScreenState(name: "otp") { h in
        h.core.signInResults = [.failure(CoreError.OtpRequired)]
        await h.controller.signIn(Harness.form)
    }

    /// The first sign-in to an address whose certificate is not trusted yet.
    static let certificatePrompt = ScreenState(name: "certificate") { h in
        h.core.signInResults = [.failure(CoreError.CertificateUntrusted(sha256: Harness.sha))]
        await h.controller.signIn(address)
    }

    static let signInFailed = ScreenState(name: "signInFailed") { h in
        h.core.signInResults = [.failure(CoreError.NotAuthenticated)]
        await h.controller.signIn(Harness.form)
    }
}
