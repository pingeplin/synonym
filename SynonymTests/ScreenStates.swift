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

    // MARK: Transfers and issues

    /// Five transfers run; the menu shows three of them.
    static let syncing = activity("syncing", transfers: runningTransfers)

    static let syncingWithIssues = activity("syncing-issues", transfers: runningTransfers, issues: boardIssues)

    /// One failed upload and three finished transfers, as on the board.
    static let recent = activity("recent", transfers: finishedTransfers)

    static let recentWithIssues = activity("recent-issues", transfers: finishedTransfers, issues: boardIssues)

    static let issues = activity("issues", issues: boardIssues)

    /// More issues than the tab has room for, with a long name and a reason of two lines.
    static let manyIssues = activity("issues-many", issues: (1...9).map(numberedIssue))

    private static func numberedIssue(_ number: Int) -> IssueRecord {
        let longName = "二〇二六年度第三季各部門預算執行情形與差異分析報告（最終修訂版）.xlsx"
        let isLocked = number % 3 == 0
        return IssueRecord(
            itemID: "file-\(number)", parentID: "folder-1", name: number == 2 ? longName : "報告 \(number).docx",
            operation: number % 2 == 0 ? .move : .create, errorClass: isLocked ? .locked : .quota,
            action: isLocked ? .reveal : .retry, firstSeen: 1, lastSeen: Int64(100 - number)
        )
    }

    /// Signed in on the LAN route with the menu open, and `activity.json` written at second 1.
    private static func activity(_ name: String, transfers: [Transfer] = [], issues: [IssueRecord] = []) -> ScreenState {
        ScreenState(name: name) { h in
            await running.arrange(h)
            h.activity.snapshot = ActivitySnapshot(
                writer: "w", writtenAt: h.milliseconds(1),
                transfers: transfers.enumerated().map { index, transfer in transfer.record(index, h) },
                issues: issues
            )
            await h.clock.advance(to: 2)
        }
    }

    private struct Transfer {
        let name: String
        let direction: TransferDirection
        let done: UInt64
        let total: UInt64
        var state = TransferState.active
        var errorClass: ErrorClass?

        @MainActor
        func record(_ index: Int, _ h: Harness) -> TransferRecord {
            TransferRecord(
                id: "t\(index)", itemID: "t\(index)", parentID: "folder-1", name: name, direction: direction,
                doneBytes: done, totalBytes: total, state: state, startedAt: h.milliseconds(Double(index) / 100),
                finishedAt: state == .active ? nil : h.milliseconds(1 - Double(index) / 100), errorClass: errorClass
            )
        }
    }

    private static let runningTransfers = [
        Transfer(name: "專案簡報.key", direction: .download, done: 52_100_000, total: 84_000_000),
        Transfer(name: "IMG_2041.heic", direction: .upload, done: 1_900_000, total: 4_200_000),
        Transfer(name: "二〇二六年度第三季各部門預算執行情形與差異分析報告.xlsx", direction: .download, done: 7_300_000, total: 40_600_000),
        Transfer(name: "a.bin", direction: .upload, done: 0, total: 20_000_000),
        Transfer(name: "b.bin", direction: .upload, done: 0, total: 12_800_000),
    ]

    private static let finishedTransfers = [
        Transfer(name: "專案簡報.key", direction: .download, done: 84_000_000, total: 84_000_000, state: .completed),
        Transfer(name: "IMG_2041.heic", direction: .upload, done: 4_200_000, total: 4_200_000, state: .completed),
        Transfer(name: "合約草稿.docx", direction: .upload, done: 0, total: 2_000_000, state: .failed, errorClass: .quota),
        Transfer(name: "年度報表.xlsx", direction: .download, done: 40_600_000, total: 40_600_000, state: .completed),
        Transfer(name: "舊檔案.txt", direction: .download, done: 1000, total: 1000, state: .completed),
    ]

    private static let boardIssues = [
        IssueRecord(itemID: nil, parentID: "folder-1", name: "合約草稿.docx", operation: .create, errorClass: .quota, action: .retry, firstSeen: 1, lastSeen: 30),
        IssueRecord(itemID: "f2", parentID: "folder-2", name: "報告:最終版.docx", operation: .rename, errorClass: .illegalName, action: .rename, firstSeen: 1, lastSeen: 20),
        IssueRecord(itemID: "f3", parentID: "folder-3", name: "薪資表.xlsx", operation: .modifyContent, errorClass: .permission, action: .reveal, firstSeen: 1, lastSeen: 10),
    ]
}
