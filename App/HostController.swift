import Combine
import Foundation
import Shared

enum HostMode {
    /// The menu-bar app: timers, network and system events.
    case interactive
    /// A command-line action: one flow, then exit; no timers and no waiting for the user.
    case commandLine
}

struct HostDependencies {
    let factory: CoreFactory
    let domains: DomainManaging
    let accounts: AccountStoring
    let cleaner: LocalDataCleaning
    let sleeper: Sleeper
    let network: NetworkMonitoring
    let events: SystemEvents
    let probe: FolderProbe
    let log: HostLogging
    let loginItems: LoginItemManaging
    let storePath: String
    let localNetwork: LocalNetworkChecking
    let relay: RelayHosting
    let traffic: TrafficCounting
    let revealer: FolderRevealing
    let notifier: UserNotifying
    let activity: ActivityReading
}

/// The HostApp state machine (spec 2611.0007, Data Flow). Views only read it and call its methods.
@MainActor
final class HostController: ObservableObject {
    static let enableCheckInterval = 5.0

    @Published private(set) var state: HostState = .signedOut
    @Published private(set) var route: ConnectionRoute?
    @Published private(set) var menuIsOpen = false
    @Published private(set) var trafficRate: TrafficRate?
    @Published private(set) var fieldErrors: [SignInField: String] = [:]
    @Published private(set) var signInError: String?
    @Published private(set) var needsOtp = false
    @Published private(set) var pollInterval: Int
    @Published private(set) var relayChoice: RelayChoice
    @Published private(set) var launchAtLogin = false
    @Published private(set) var storage: StorageUsage?
    /// `activity.json` as it was read last; nil without a file.
    @Published private(set) var activity: ActivitySnapshot?
    /// What to show of `activity` at the time of the last read.
    @Published private(set) var activityDigest = ActivityDigest.empty

    private(set) var lastRegisterReport: RegisterReport?
    private(set) var lastRemoveFailure: DomainRegistrar.RemoveFailure?
    private(set) var lastFailure: Error?

    private let deps: HostDependencies
    private let mode: HostMode
    private let records: AccountRecords
    private let domainOps: DomainOperations
    private let scheduler: PollScheduler
    private let meter: TrafficMeter
    private let storageMonitor: StorageMonitor
    private let activityMeter: ActivityMeter
    private let syncPause: SyncPause
    private let signals: ErrorSignals
    private var pauseChanging = false
    private var core: CoreFacade?
    private var lastSync: Date?
    private var registrationPending = false
    private var registrationTask: Task<Void, Never>?
    private var enableWatch: Task<Void, Never>?
    private var listeners: [Task<Void, Never>] = []
    private var epoch = 0
    private var lastNetwork: Bool?
    private var prompt: PromptOrigin = .running
    private var signInOrigin: HostState = .signedOut
    private var otpAttempt: (draft: SignInDraft, core: CoreFacade)?
    private var signInCall: SignInCall?
    private var trustDevice = true

    static let lockedKeychainRetrySeconds: Double = 5

    init(deps: HostDependencies, mode: HostMode = .interactive) {
        self.deps = deps
        self.mode = mode
        records = AccountRecords(accounts: deps.accounts, log: deps.log)
        domainOps = DomainOperations(domains: deps.domains, probe: deps.probe, sleeper: deps.sleeper, log: deps.log)
        let config = deps.accounts.loadConfig()
        scheduler = PollScheduler(sleeper: deps.sleeper, interval: config?.pollIntervalSeconds ?? PollScheduler.defaultInterval)
        meter = TrafficMeter(traffic: deps.traffic, sleeper: deps.sleeper)
        storageMonitor = StorageMonitor(sleeper: deps.sleeper, log: deps.log)
        activityMeter = ActivityMeter(activity: deps.activity, sleeper: deps.sleeper)
        syncPause = SyncPause(records: records, domainOps: domainOps, log: deps.log)
        signals = ErrorSignals(domainOps: domainOps)
        pollInterval = scheduler.interval
        relayChoice = config?.relayChoice ?? .ask
        launchAtLogin = config != nil
        scheduler.poll = { [weak self] in await self?.performPoll() }
        scheduler.mayRunPending = { [weak self] in self?.state.pollsOnNetworkChange ?? false }
        meter.rateChanged = { [weak self] in self?.trafficRate = $0 }
        storageMonitor.changed = { [weak self] in self?.showStorage($0) }
        activityMeter.changed = { [weak self] in self?.showActivity($0, $1) }
        listenToSystem()
    }

    // MARK: Start-up

    /// Launch without a command-line action: clean up the spike, start the extension's relay,
    /// resume the stored account, register the domain, then remove the old `spike` domain.
    @discardableResult
    func start() -> Task<Void, Never> {
        do {
            try deps.cleaner.deleteSpikeKeychainItem()
        } catch {
            deps.log.info("spike keychain item: \(reasonName(error))")
        }
        return Task {
            await startRelay()
            requestSignal(.cannotSynchronize)
            await resumeStoredAccount()
            await domainOps.removeSpikeIfListed()
        }
    }

    /// Before the domain is registered, so the extension finds the relay at its first request.
    /// A failure is only logged: without the relay the extension connects directly.
    private func startRelay() async {
        guard mode == .interactive else { return }
        do {
            _ = try await deps.relay.start(targets: self)
            requestSignal(.serverUnreachable)
        } catch {
            deps.log.warn("relay unavailable: \(reasonName(error))")
        }
    }

    /// The app is quitting: the relay stops and deletes `relay.json`.
    func willTerminate() {
        deps.relay.stop()
    }

    private func resumeStoredAccount() async {
        guard let config = deps.accounts.loadConfig() else {
            signals.reset()
            setState(.signedOut)
            return
        }
        guard await loadStoredCoreOnceUnlocked() else {
            setState(.needsSignIn)
            return
        }
        updateSecretsAccessibility()
        let ids = (try? await deps.domains.domainIDs()) ?? []
        if ids.contains(Identifiers.domainID) {
            await registerDomain(resume: false)
        } else {
            deps.log.info("domain missing for \(config.target.isQuickConnect ? "QuickConnect" : "direct") target; polling first")
            await firstPoll()
        }
    }

    /// Builds the core from the stored account; false without a stored password or when the
    /// keychain cannot be read.
    @discardableResult
    func loadStoredCore() -> Bool {
        do {
            return try buildStoredCore()
        } catch {
            deps.log.warn("cannot read the keychain: \(reasonName(error))")
            return false
        }
    }

    /// `loadStoredCore`, but a locked keychain is read again every few seconds: a login item can
    /// start before the user unlocks the Mac, for example after a system update.
    private func loadStoredCoreOnceUnlocked() async -> Bool {
        var waited = false
        while true {
            do {
                let loaded = try buildStoredCore()
                if waited {
                    deps.log.info("keychain unlocked")
                }
                return loaded
            } catch let error as KeychainError where error.isLocked {
                if !waited {
                    deps.log.info("keychain locked; waiting for the unlock")
                }
                waited = true
                do {
                    try await deps.sleeper.sleep(seconds: Self.lockedKeychainRetrySeconds)
                } catch {
                    return false
                }
            } catch {
                deps.log.warn("cannot read the keychain: \(reasonName(error))")
                return false
            }
        }
    }

    /// Items saved before the accessibility changed still lock with the screen.
    private func updateSecretsAccessibility() {
        do {
            try deps.accounts.updateSecretsAccessibility()
        } catch {
            deps.log.warn("cannot update the keychain accessibility: \(reasonName(error))")
        }
    }

    private func buildStoredCore() throws -> Bool {
        guard let stored = try AccountRecords.storedCredentials(deps.accounts) else {
            return false
        }
        do {
            replaceCore(try deps.factory.make(config: stored.config.coreConfig(storePath: deps.storePath), secrets: stored.secrets))
            return true
        } catch {
            lastFailure = error
            deps.log.warn("cannot create core: \(reasonName(error))")
            return false
        }
    }

    private func listenToSystem() {
        guard mode == .interactive else { return }
        let updates = deps.network.updates
        let events = deps.events.events
        listeners.append(Task { [weak self] in
            for await satisfied in updates {
                self?.networkChanged(satisfied)
            }
        })
        listeners.append(Task { [weak self] in
            for await event in events {
                self?.systemEvent(event)
            }
        })
    }

    // MARK: Sign-in

    /// Field errors when the form is incomplete; then the same flow as `signIn(draft:)`.
    func signIn(_ form: SignInForm) async {
        switch Self.validate(form, relayChoice: deps.accounts.loadConfig()?.relayChoice ?? .ask) {
        case .failure(let errors):
            fieldErrors = errors.errors
        case .success(let draft):
            await signIn(draft: SignInValidator.keepingPin(draft, stored: deps.accounts.loadConfig()?.target))
        }
    }

    /// The sign-in flow after the form: core, `sign_in`, saved account, first poll, registration.
    func signIn(draft: SignInDraft) async {
        fieldErrors = [:]
        signInError = nil
        signInOrigin = state == .needsSignIn ? .needsSignIn : .signedOut
        await attempt(draft, otp: nil)
    }

    func submitOtp(_ code: String, trustDevice: Bool) async {
        guard let pending = otpAttempt else { return }
        self.trustDevice = trustDevice
        await attempt(pending.draft, otp: code)
    }

    static func validate(_ form: SignInForm, relayChoice: RelayChoice) -> Result<SignInDraft, SignInFieldErrors> {
        SignInValidator.validate(form, relayChoice: relayChoice)
    }

    private func attempt(_ draft: SignInDraft, otp: String?) async {
        let candidate: CoreFacade
        if otp != nil, let pending = otpAttempt {
            candidate = pending.core
        } else {
            do {
                let secrets = Secrets(password: draft.password, deviceName: nil, did: nil)
                candidate = try deps.factory.make(config: config(for: draft).coreConfig(storePath: deps.storePath), secrets: secrets)
            } catch {
                failSignIn(error)
                return
            }
        }
        let call = SignInCall(core: candidate)
        signInCall = call
        let outcome = await call.run(otp: otp)
        guard signInCall === call, let outcome else { return }
        signInCall = nil
        switch outcome {
        case .success(let result):
            await completeSignIn(draft, core: candidate, result: result)
        case .failure(let error as CoreError):
            lastFailure = error
            switch error {
            case .OtpRequired where otp == nil:
                otpAttempt = (draft, candidate)
                needsOtp = true
                setState(signInOrigin)
            default:
                if let asked = HostState.prompt(for: error) {
                    prompt = .signIn(draft)
                    setState(asked)
                } else {
                    failSignIn(error)
                }
            }
        case .failure(let error):
            failSignIn(error)
        }
    }

    /// Leaves the code step, or abandons the `signIn` call that is running: back to the state
    /// where the sign-in started, with nothing written. Does nothing at any other time.
    func cancelSignIn() {
        if let call = signInCall {
            signInCall = nil
            call.abandon()
        } else if let pending = otpAttempt {
            Task { await pending.core.shutdown() }
        } else {
            return
        }
        otpAttempt = nil
        needsOtp = false
        setState(signInOrigin)
    }

    /// A sign-in again (`needsSignIn`) keeps the pause choice of the stored account.
    private func config(for draft: SignInDraft) -> AccountConfig {
        AccountConfig(
            target: draft.target,
            account: draft.account,
            relayChoice: draft.relayChoice,
            pollIntervalSeconds: scheduler.interval,
            syncPaused: signInOrigin == .needsSignIn && syncPause.isStored
        )
    }

    private func failSignIn(_ error: Error) {
        deps.log.info("sign-in failed: \(reasonName(error))")
        lastFailure = error
        otpAttempt = nil
        needsOtp = false
        setState(signInOrigin)
        signInError = HostStatusText.signInError(error)
    }

    private func completeSignIn(_ draft: SignInDraft, core: CoreFacade, result: SignInResult) async {
        let secrets = Secrets(
            password: draft.password,
            deviceName: trustDevice ? result.deviceName : nil,
            did: trustDevice ? result.did : nil
        )
        do {
            try records.save(secrets, config(for: draft))
        } catch {
            failSignIn(error)
            return
        }
        deps.accounts.clearPendingAttention()
        relayChoice = draft.relayChoice
        otpAttempt = nil
        needsOtp = false
        replaceCore(core)
        if signInOrigin == .needsSignIn {
            requestSignal(.notAuthenticated)
        }
        if signInOrigin == .signedOut, mode == .interactive {
            setLaunchAtLogin(true)
        }
        await firstPoll()
    }

    /// The domain is registered only after the first successful poll, so Finder never shows an
    /// empty Synonym folder. Until then the state is `registering`, and scheduled polls continue.
    private func firstPoll() async {
        registrationPending = true
        setState(.registering)
        await scheduler.pollNow()?.value
        await registrationTask?.value
    }

    private func replaceCore(_ new: CoreFacade) {
        let old = core
        core = new
        if let old, old !== new {
            storageMonitor.reset()
            Task { await old.shutdown() }
        }
    }

    // MARK: Prompts

    var certificateActions: [CertificateAction] {
        guard case .needsCertificateTrust = state else { return [] }
        return prompt.certificateActions(storedIsQuickConnect: deps.accounts.loadConfig()?.target.isQuickConnect ?? false)
    }

    /// The address shown with the fingerprint.
    var certificateTargetDescription: String {
        prompt.target(stored: deps.accounts.loadConfig()?.target)?.displayName ?? ""
    }

    func trustCertificate() async {
        guard case .needsCertificateTrust(_, let actual) = state, certificateActions.contains(.trust) else { return }
        switch prompt {
        case .signIn(var draft):
            draft.target = draft.target.trusting(actual)
            await attempt(draft, otp: nil)
        case .running:
            let saved: AccountConfig?
            do {
                saved = try records.updateConfig { $0.target = $0.target.trusting(actual) }
            } catch {
                deps.log.warn("cannot save the trusted certificate: \(reasonName(error))")
                return
            }
            guard let config = saved else { return }
            deps.accounts.clearPendingAttention()
            await restartCore(config)
        }
    }

    func retryAfterCertificate() async {
        guard certificateActions.contains(.retry) else { return }
        switch prompt {
        case .signIn(let draft):
            await attempt(draft, otp: nil)
        case .running:
            guard let config = deps.accounts.loadConfig() else { return }
            deps.accounts.clearPendingAttention()
            await restartCore(config)
        }
    }

    func cancelSignInPrompt() {
        guard case .signIn = prompt else { return }
        setState(signInOrigin)
    }

    func answerRelay(allow: Bool) async {
        guard state == .needsRelayConsent else { return }
        let choice: RelayChoice = allow ? .allow : .deny
        switch prompt {
        case .signIn(var draft):
            draft.relayChoice = choice
            await attempt(draft, otp: nil)
        case .running:
            saveRelayChoice(choice)
            deps.accounts.clearPendingAttention()
            if allow {
                await domainOps.signalWorkingSet()
            }
            setState(.running(lastSync: lastSync))
            await scheduler.pollNow()?.value
        }
    }

    /// Settings: ask again before using the relay.
    func askBeforeRelay() {
        saveRelayChoice(.ask)
    }

    private func saveRelayChoice(_ choice: RelayChoice) {
        do {
            try records.updateConfig { $0.relayChoice = choice }
        } catch {
            deps.log.warn("cannot save the relay choice: \(reasonName(error))")
        }
        relayChoice = choice
        core?.setRelayPolicy(choice)
    }

    private func restartCore(_ config: AccountConfig) async {
        let secrets = (try? deps.accounts.loadSecrets(account: config.account)) ?? nil
        do {
            replaceCore(try deps.factory.make(config: config.coreConfig(storePath: deps.storePath), secrets: secrets))
        } catch {
            lastFailure = error
            deps.log.warn("cannot create core: \(reasonName(error))")
            setState(.needsSignIn)
            return
        }
        setState(.running(lastSync: lastSync))
        await scheduler.pollNow()?.value
    }

    private func ask(about attention: PendingAttention) {
        prompt = .running
        setState(HostState(attention))
    }

    // MARK: Domain registration

    private func registerDomain(resume: Bool) async {
        setState(.registering)
        let task = Task { await runRegistration(resume: resume) }
        registrationTask = task
        await task.value
    }

    func retryRegistration() async {
        guard case .error(.registerFailed) = state else { return }
        await registerDomain(resume: false)
    }

    private func runRegistration(resume: Bool) async {
        let outcome = await domainOps.register(resume: resume)
        guard state == .registering else { return }
        switch outcome {
        case .ready(let report):
            lastRegisterReport = report
            let paused = syncPause.isStored ? await syncPause.disconnect() : false
            guard state == .registering else { return }
            if paused {
                setState(.paused)
            } else {
                setState(.running(lastSync: lastSync))
                await domainOps.signalWorkingSet()
                await sendSignals()
            }
        case .needsEnable(let report):
            lastRegisterReport = report
            setState(.needsEnable)
            watchEnable()
        case .failed(let report):
            lastRegisterReport = report
            setState(.error(.registerFailed(retries: report.retries, waited: report.waited)))
        }
    }

    private func watchEnable() {
        guard mode == .interactive else { return }
        enableWatch?.cancel()
        let sleeper = deps.sleeper
        enableWatch = Task { [weak self] in
            while self?.state == .needsEnable {
                do {
                    try await sleeper.sleep(seconds: Self.enableCheckInterval)
                } catch {
                    return
                }
                await self?.checkEnabled()
            }
        }
    }

    private func checkEnabled() async {
        guard state == .needsEnable,
              (try? await deps.domains.isUserEnabled(Identifiers.domainID)) == true,
              state == .needsEnable
        else {
            return
        }
        await registerDomain(resume: true)
    }

    // MARK: Polling

    func syncNow() {
        guard state.polls else { return }
        scheduler.pollNow()
    }

    func setPollInterval(_ seconds: Int) {
        let clamped = PollScheduler.clamp(seconds)
        do {
            try records.updateConfig { $0.pollIntervalSeconds = clamped }
        } catch {
            deps.log.warn("cannot save the poll interval: \(reasonName(error))")
        }
        scheduler.setInterval(clamped)
        pollInterval = clamped
    }

    private func performPoll() async {
        guard let core else { return }
        if let attention = deps.accounts.loadPendingAttention() {
            ask(about: attention)
            return
        }
        let epoch = epoch
        do {
            let summary = try await core.pollOnce()
            guard epoch == self.epoch else { return }
            await pollSucceeded(summary, core: core, epoch: epoch)
        } catch {
            guard epoch == self.epoch else { return }
            pollFailed(error)
        }
    }

    private func pollSucceeded(_ summary: PollSummary, core: CoreFacade, epoch: Int) async {
        lastSync = deps.sleeper.now
        route = summary.route
        if mode == .interactive {
            storageMonitor.refreshIfDue(core)
            signals.pollSucceeded(lockedIssue: activityMeter.read().hasLockedIssue)
        }
        let domainReady = !registrationPending
        if domainReady {
            setState(.running(lastSync: lastSync))
            if summary.journalAdded > 0 {
                await domainOps.signalWorkingSet()
            }
            await sendSignals()
        }
        do {
            if let found = try await core.reconcileIfDue(), found > 0 {
                deps.log.warn("reconcile found \(found) changes that polling missed")
                if domainReady {
                    await domainOps.signalWorkingSet()
                }
            }
        } catch {
            deps.log.info("reconcile failed: \(reasonName(error))")
        }
        guard !domainReady, epoch == self.epoch else { return }
        registrationPending = false
        setState(.registering)
        registrationTask = Task { await runRegistration(resume: false) }
    }

    private func pollFailed(_ error: Error) {
        lastFailure = error
        route = nil
        signals.connectionLost()
        guard let core = error as? CoreError else {
            deps.log.warn("poll failed: \(reasonName(error))")
            return
        }
        switch core {
        case .ServerUnreachable:
            setState(.error(.unreachable))
        case .NotAuthenticated, .OtpRequired, .OtpInvalid:
            setState(.needsSignIn)
        default:
            if let asked = HostState.prompt(for: core) {
                prompt = .running
                setState(asked)
            } else {
                deps.log.warn("poll failed: \(variantName(core))")
            }
        }
    }

    // MARK: Network and system events

    func networkChanged(_ satisfied: Bool) {
        lastNetwork = satisfied
        if satisfied {
            core?.networkChanged()
            if state.pollsOnNetworkChange {
                scheduler.pollSoon()
            }
        } else if state.polls {
            epoch += 1
            signals.connectionLost()
            setState(.offline)
        }
    }

    func systemEvent(_ event: SystemEvent) {
        switch event {
        case .didWake:
            if lastNetwork != false {
                networkChanged(true)
            }
        case .didBecomeActive:
            Task { await checkEnabled() }
        }
    }

    // MARK: Pause

    /// The pause item of the 「⋯」 menu for the current state.
    var pauseAction: SyncPauseAction? {
        SyncPauseAction(state)
    }

    func togglePause() async {
        switch pauseAction {
        case .pause: await pauseSync()
        case .resume: await resumeSync()
        case nil: break
        }
    }

    /// Stores the choice, stops polling, then disconnects the domain. A poll that still runs
    /// is ignored. When the domain cannot be disconnected, the sync continues.
    func pauseSync() async {
        guard state.syncs, !pauseChanging, syncPause.store(true) else { return }
        pauseChanging = true
        defer { pauseChanging = false }
        epoch += 1
        setState(.paused)
        guard await !syncPause.disconnect(), state == .paused else { return }
        await continueSync()
    }

    /// Clears the choice and reconnects the domain, then polls at once. When the domain cannot
    /// be reconnected, the sync stays paused.
    func resumeSync() async {
        guard state == .paused, !pauseChanging, syncPause.store(false) else { return }
        pauseChanging = true
        defer { pauseChanging = false }
        guard await syncPause.reconnect(), state == .paused else { return }
        requestSignal(.cannotSynchronize)
        await continueSync()
    }

    private func continueSync() async {
        guard lastNetwork != false else {
            signals.connectionLost()
            setState(.offline)
            return
        }
        setState(.running(lastSync: lastSync))
        await sendSignals()
        await scheduler.pollNow()?.value
    }

    // MARK: Error signals

    /// 「重試」 of the issue list: the system tries again every operation that waits because of
    /// this kind of error. Nothing is sent for a kind that the system tries again by itself.
    func retryIssues(_ errorClass: ErrorClass) async {
        guard let kind = ResolvableError(retrying: errorClass) else { return }
        requestSignal(kind)
        await sendSignals()
    }

    /// Only the menu-bar app signals; a command-line action leaves the system as it is.
    private func requestSignal(_ kind: ResolvableError) {
        guard mode == .interactive else { return }
        signals.request(kind)
    }

    /// The requests wait while the domain is not registered or not connected.
    private func sendSignals() async {
        guard state.syncs else { return }
        await signals.send()
    }

    // MARK: Sign-out

    /// Stops polling, logs out, removes the domain and every local copy of the account.
    func signOut() async {
        guard state != .signingOut else { return }
        epoch += 1
        storageMonitor.reset()
        enableWatch?.cancel()
        setState(.signingOut)
        await scheduler.waitForInFlight()
        if let core {
            await core.shutdown()
        }
        core = nil
        let outcome = await domainOps.remove()
        do {
            try deps.accounts.deleteSecrets()
        } catch {
            deps.log.warn("cannot delete the keychain item: \(reasonName(error))")
        }
        do {
            try deps.cleaner.deleteStoreFiles()
        } catch {
            deps.log.warn("cannot delete the store: \(reasonName(error))")
        }
        do {
            try deps.cleaner.deleteActivityFile()
        } catch {
            deps.log.warn("cannot delete the activity file: \(reasonName(error))")
        }
        showActivity(nil, .empty)
        signals.reset()
        deps.accounts.clearConfig()
        deps.accounts.clearPendingAttention()
        setLaunchAtLogin(false)
        lastSync = nil
        route = nil
        registrationPending = false
        otpAttempt = nil
        needsOtp = false
        relayChoice = .ask
        finishRemoval(outcome)
    }

    /// After a failed removal: only the removal runs again.
    func retryRemoval() async {
        guard case .error(.removeFailed) = state else { return }
        setState(.signingOut)
        finishRemoval(await domainOps.remove())
    }

    private func finishRemoval(_ outcome: DomainRegistrar.RemoveOutcome) {
        switch outcome {
        case .removed:
            lastRemoveFailure = nil
            setState(.signedOut)
        case .failed(let failure):
            lastRemoveFailure = failure
            setState(.error(.removeFailed(recoveries: failure.recoveries, waited: failure.waited)))
        }
    }

    /// Logs out without changing anything else (command-line actions).
    func shutdownCore() async {
        await core?.shutdown()
    }

    // MARK: Menu

    /// The menu window appeared: the transfer rates and `activity.json` are sampled until
    /// `menuClosed`.
    func menuOpened() {
        guard !menuIsOpen else { return }
        menuIsOpen = true
        meter.start()
        activityMeter.start()
    }

    func menuClosed() {
        guard menuIsOpen else { return }
        meter.stop()
        activityMeter.stop()
        menuIsOpen = false
        trafficRate = nil
    }

    // MARK: Settings

    func setLaunchAtLogin(_ enabled: Bool) {
        do {
            if enabled {
                try deps.loginItems.register()
            } else {
                try deps.loginItems.unregister()
            }
        } catch {
            deps.log.info("login item: \(reasonName(error))")
        }
        launchAtLogin = enabled
    }

    /// 帳號 tab: the view appeared, so the storage row is read again.
    func accountTabAppeared() {
        guard mode == .interactive, accountPane == .signedIn, let core else { return }
        storageMonitor.refresh(core)
    }

    private func showStorage(_ usage: StorageUsage?) {
        if storage != usage {
            storage = usage
        }
    }

    /// 進階 tab: shows the Synonym folder in Finder.
    func revealFolder() async {
        guard ExtensionStatus(state).canRevealFolder else { return }
        do {
            deps.revealer.reveal(try await deps.domains.userVisibleURL(Identifiers.domainID))
        } catch {
            deps.log.warn("cannot find the sync folder: \(reasonName(error))")
        }
    }

    /// Shows the item of an issue in Finder: the folder `parentID` of the issue, plus its name.
    func revealIssue(_ issue: IssueRecord) async {
        guard ExtensionStatus(state).canRevealFolder else { return }
        do {
            let folder = try await deps.domains.itemURL(Identifiers.domainID, itemID: issue.parentID)
            deps.revealer.reveal(folder.appendingPathComponent(issue.name))
        } catch {
            deps.log.warn("cannot find the item of the issue: \(reasonName(error))")
        }
    }

    private func showActivity(_ snapshot: ActivitySnapshot?, _ digest: ActivityDigest) {
        if activity != snapshot {
            activity = snapshot
        }
        if activityDigest != digest {
            activityDigest = digest
        }
    }

    // MARK: State

    /// What the menu shows above the actions.
    var statusLines: [String] {
        HostStatusText.lines(state: state, route: route, menuIsOpen: menuIsOpen, trafficRate: trafficRate)
    }

    var isSignedIn: Bool {
        state.isSignedIn
    }

    var menuModel: MenuModel {
        MenuModel(
            state: state, route: route, menuIsOpen: menuIsOpen, trafficRate: trafficRate,
            activity: activityDigest, now: deps.sleeper.unixMilliseconds, timeZone: .current
        )
    }

    var accountPane: AccountPane {
        AccountPane(state: state, needsOtp: needsOtp)
    }

    var accountSummary: AccountSummary? {
        deps.accounts.loadConfig().map { AccountSummary(account: $0.account, target: $0.target.displayName) }
    }

    private func setState(_ new: HostState) {
        let old = state
        if state != new {
            state = new
        }
        notify(from: old, to: new)
        let awaitingFirstPoll = registrationPending && new == .registering
        if mode == .interactive, new.polls || awaitingFirstPoll {
            scheduler.activate()
        } else {
            scheduler.deactivate()
        }
    }
}

extension HostController {
    /// Only the menu-bar app notifies; a command-line action shows nothing.
    private func notify(from old: HostState, to new: HostState) {
        guard mode == .interactive else { return }
        for step in AttentionNotice.steps(from: old, to: new, menuIsOpen: menuIsOpen) {
            switch step {
            case .post(let notice): deps.notifier.post(notice)
            case .withdraw(let notice): deps.notifier.withdraw(notice)
            }
        }
    }
}

/// The relay's allow-list is what the current core may connect to; none without a core.
extension HostController: RelayTargetSource {
    func relayTargets() async -> [RelayTarget] {
        guard let core else { return [] }
        return await core.relayTargets()
    }
}
