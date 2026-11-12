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
}

struct SignInForm: Equatable {
    enum Target: Equatable {
        case quickConnect(String)
        case address(String)
    }

    var target: Target
    var account: String
    var password: String
}

enum SignInField: Hashable {
    case target, account, password
}

/// The sign-in answers so far; written only after a successful sign-in.
struct SignInDraft: Equatable {
    var target: ConnectTarget
    var account: String
    var password: String
    var relayChoice: RelayChoice
}

enum CertificateAction: Equatable {
    case trust, retry, cancel, signOut
}

extension ConnectTarget {
    var isQuickConnect: Bool {
        if case .quickConnect = self { true } else { false }
    }

    func trusting(_ sha256: String) -> ConnectTarget {
        switch self {
        case .quickConnect: self
        case .direct(let host, let port, _): .direct(host: host, port: port, trustedSha256: sha256)
        }
    }
}

/// The HostApp state machine (spec 2611.0007, Data Flow). Views only read it and call its methods.
@MainActor
final class HostController: ObservableObject {
    static let defaultPort: UInt16 = 5001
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

    private(set) var lastRegisterReport: RegisterReport?
    private(set) var lastRemoveFailure: DomainRegistrar.RemoveFailure?
    private(set) var lastFailure: Error?

    private enum PromptOrigin {
        case signIn(SignInDraft)
        case running
    }

    private let deps: HostDependencies
    private let mode: HostMode
    private let registrar: DomainRegistrar
    private let scheduler: PollScheduler
    private let meter: TrafficMeter
    private var core: CoreFacade?
    private var lastSync: Date?
    private var registrationPending = false
    private var registrationTask: Task<Void, Never>?
    private var enableWatch: Task<Void, Never>?
    private var listeners: [Task<Void, Never>] = []
    private var domainTail: Task<Void, Never>?
    private var epoch = 0
    private var lastNetwork: Bool?
    private var prompt: PromptOrigin = .running
    private var signInOrigin: HostState = .signedOut
    private var otpAttempt: (draft: SignInDraft, core: CoreFacade)?
    private var trustDevice = true

    init(deps: HostDependencies, mode: HostMode = .interactive) {
        self.deps = deps
        self.mode = mode
        registrar = DomainRegistrar(domains: deps.domains, probe: deps.probe, sleeper: deps.sleeper, log: deps.log)
        let config = deps.accounts.loadConfig()
        scheduler = PollScheduler(sleeper: deps.sleeper, interval: config?.pollIntervalSeconds ?? PollScheduler.defaultInterval)
        meter = TrafficMeter(traffic: deps.traffic, sleeper: deps.sleeper)
        pollInterval = scheduler.interval
        relayChoice = config?.relayChoice ?? .ask
        launchAtLogin = config != nil
        scheduler.poll = { [weak self] in await self?.performPoll() }
        scheduler.mayRunPending = { [weak self] in self?.state.pollsOnNetworkChange ?? false }
        meter.rateChanged = { [weak self] in self?.trafficRate = $0 }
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
            await resumeStoredAccount()
            await removeSpikeDomain()
        }
    }

    /// Before the domain is registered, so the extension finds the relay at its first request.
    /// A failure is only logged: without the relay the extension connects directly.
    private func startRelay() async {
        guard mode == .interactive else { return }
        do {
            _ = try await deps.relay.start(targets: self)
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
            setState(.signedOut)
            return
        }
        guard loadStoredCore() else {
            setState(.needsSignIn)
            return
        }
        let ids = (try? await deps.domains.domainIDs()) ?? []
        if ids.contains(Identifiers.domainID) {
            await registerDomain(resume: false)
        } else {
            deps.log.info("domain missing for \(config.target.isQuickConnect ? "QuickConnect" : "direct") target; polling first")
            await firstPoll()
        }
    }

    /// Builds the core from the stored account; false without a stored password.
    @discardableResult
    func loadStoredCore() -> Bool {
        guard let config = deps.accounts.loadConfig(),
              let secrets = (try? deps.accounts.loadSecrets(account: config.account)) ?? nil
        else {
            return false
        }
        do {
            replaceCore(try deps.factory.make(config: config.coreConfig(storePath: deps.storePath), secrets: secrets))
            return true
        } catch {
            lastFailure = error
            deps.log.warn("cannot create core: \(reasonName(error))")
            return false
        }
    }

    private func removeSpikeDomain() async {
        guard let ids = try? await deps.domains.domainIDs(), ids.contains(Identifiers.spikeDomainID) else {
            return
        }
        let outcome = await serialized { [registrar] in
            await registrar.remove(Identifiers.spikeDomainID, displayName: Identifiers.spikeDomainDisplayName)
        }
        if case .failed = outcome {
            deps.log.warn("the old spike domain was not removed")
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
            await signIn(draft: keepingStoredPin(draft))
        }
    }

    /// Signing in again to the same direct address keeps the certificate the user trusted, so a
    /// changed certificate shows as `CertificateChanged` with the old fingerprint.
    private func keepingStoredPin(_ draft: SignInDraft) -> SignInDraft {
        guard case .direct(let host, let port, nil) = draft.target,
              case .direct(let storedHost, let storedPort, let pin?) = deps.accounts.loadConfig()?.target,
              storedHost == host, storedPort == port
        else {
            return draft
        }
        var pinned = draft
        pinned.target = .direct(host: host, port: port, trustedSha256: pin)
        return pinned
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

    struct FieldErrors: Error {
        let errors: [SignInField: String]
    }

    static func validate(_ form: SignInForm, relayChoice: RelayChoice) -> Result<SignInDraft, FieldErrors> {
        var errors: [SignInField: String] = [:]
        var target: ConnectTarget?
        switch form.target {
        case .quickConnect(let id):
            let id = id.trimmingCharacters(in: .whitespacesAndNewlines)
            if id.isEmpty {
                errors[.target] = "請輸入 QuickConnect ID"
            } else {
                target = .quickConnect(id: id)
            }
        case .address(let address):
            if isIPv6Literal(address) {
                errors[.target] = "不支援 IPv6 位址，請改用主機名稱或 IPv4 位址"
            } else {
                target = parseAddress(address)
                if target == nil {
                    errors[.target] = "位址的格式是 host 或 host:port（port 1–65535）"
                }
            }
        }
        let account = form.account.trimmingCharacters(in: .whitespacesAndNewlines)
        if account.isEmpty {
            errors[.account] = "請輸入帳號"
        }
        if form.password.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            errors[.password] = "請輸入密碼"
        }
        guard errors.isEmpty, let target else {
            return .failure(FieldErrors(errors: errors))
        }
        return .success(SignInDraft(target: target, account: account, password: form.password, relayChoice: relayChoice))
    }

    /// `[…]` or two or more colons. TLS through the relay cannot use an IPv6 literal as the
    /// server name (spec 2611.0008).
    static func isIPv6Literal(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("[") || trimmed.filter { $0 == ":" }.count >= 2
    }

    /// `host` (port 5001) or `host:port` with a port in 1–65535.
    static func parseAddress(_ text: String) -> ConnectTarget? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = trimmed.split(separator: ":", omittingEmptySubsequences: false).map(String.init)
        guard let host = parts.first, !host.isEmpty, parts.count <= 2 else {
            return nil
        }
        var port = defaultPort
        if parts.count == 2 {
            guard let value = UInt16(parts[1]), value >= 1 else { return nil }
            port = value
        }
        return .direct(host: host, port: port, trustedSha256: nil)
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
        do {
            let result = try await candidate.signIn(otp: otp)
            await completeSignIn(draft, core: candidate, result: result)
        } catch let error as CoreError {
            lastFailure = error
            switch error {
            case .OtpRequired where otp == nil:
                otpAttempt = (draft, candidate)
                needsOtp = true
                setState(signInOrigin)
            case .CertificateUntrusted(let sha256):
                prompt = .signIn(draft)
                setState(.needsCertificateTrust(expected: nil, actual: sha256))
            case .CertificateChanged(let expected, let actual):
                prompt = .signIn(draft)
                setState(.needsCertificateTrust(expected: expected, actual: actual))
            case .RelayConsentRequired:
                prompt = .signIn(draft)
                setState(.needsRelayConsent)
            default:
                failSignIn(error)
            }
        } catch {
            failSignIn(error)
        }
    }

    private func config(for draft: SignInDraft) -> AccountConfig {
        AccountConfig(target: draft.target, account: draft.account, relayChoice: draft.relayChoice, pollIntervalSeconds: scheduler.interval)
    }

    private func failSignIn(_ error: Error) {
        deps.log.info("sign-in failed: \(reasonName(error))")
        lastFailure = error
        otpAttempt = nil
        needsOtp = false
        setState(signInOrigin)
        signInError = Self.describe(error)
    }

    private func completeSignIn(_ draft: SignInDraft, core: CoreFacade, result: SignInResult) async {
        let secrets = Secrets(
            password: draft.password,
            deviceName: trustDevice ? result.deviceName : nil,
            did: trustDevice ? result.did : nil
        )
        do {
            try deps.accounts.saveSecrets(secrets, account: draft.account)
        } catch {
            failSignIn(error)
            return
        }
        do {
            try deps.accounts.saveConfig(config(for: draft))
        } catch {
            do {
                try deps.accounts.deleteSecrets()
            } catch {
                deps.log.warn("cannot delete the keychain item after a failed sign-in: \(reasonName(error))")
            }
            failSignIn(error)
            return
        }
        deps.accounts.clearPendingAttention()
        relayChoice = draft.relayChoice
        otpAttempt = nil
        needsOtp = false
        replaceCore(core)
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
            Task { await old.shutdown() }
        }
    }

    static func describe(_ error: Error) -> String {
        guard let core = error as? CoreError else {
            return "發生錯誤（\(reasonName(error))）"
        }
        switch core {
        case .NotAuthenticated: return "帳號或密碼不正確"
        case .OtpInvalid: return "驗證碼不正確"
        case .OtpRequired: return "需要驗證碼"
        case .ServerUnreachable: return "無法連線到 NAS"
        case .Api(let code, _): return "NAS 回傳錯誤 \(code)"
        default: return "登入失敗（\(variantName(core))）"
        }
    }

    // MARK: Prompts

    var certificateActions: [CertificateAction] {
        guard case .needsCertificateTrust = state else { return [] }
        switch prompt {
        case .signIn(let draft):
            return [draft.target.isQuickConnect ? .retry : .trust, .cancel]
        case .running:
            let quickConnect = deps.accounts.loadConfig()?.target.isQuickConnect ?? false
            return [quickConnect ? .retry : .trust, .signOut]
        }
    }

    /// The address shown with the fingerprint.
    var certificateTargetDescription: String {
        let target: ConnectTarget? = switch prompt {
        case .signIn(let draft): draft.target
        case .running: deps.accounts.loadConfig()?.target
        }
        switch target {
        case .direct(let host, let port, _): return "\(host):\(port)"
        case .quickConnect(let id): return id
        case nil: return ""
        }
    }

    func trustCertificate() async {
        guard case .needsCertificateTrust(_, let actual) = state, certificateActions.contains(.trust) else { return }
        switch prompt {
        case .signIn(var draft):
            draft.target = draft.target.trusting(actual)
            await attempt(draft, otp: nil)
        case .running:
            guard var config = deps.accounts.loadConfig() else { return }
            config.target = config.target.trusting(actual)
            do {
                try deps.accounts.saveConfig(config)
            } catch {
                deps.log.warn("cannot save the trusted certificate: \(reasonName(error))")
                return
            }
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
                await signalWorkingSet()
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
        if var config = deps.accounts.loadConfig() {
            config.relayChoice = choice
            do {
                try deps.accounts.saveConfig(config)
            } catch {
                deps.log.warn("cannot save the relay choice: \(reasonName(error))")
            }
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
        switch attention {
        case .relayConsent:
            setState(.needsRelayConsent)
        case .certificateUntrusted(let sha256):
            setState(.needsCertificateTrust(expected: nil, actual: sha256))
        case .certificateChanged(let expected, let actual):
            setState(.needsCertificateTrust(expected: expected, actual: actual))
        }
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
        let outcome = await serialized { [registrar] in
            resume
                ? await registrar.resumeAfterEnable(Identifiers.domainID)
                : await registrar.register(Identifiers.domainID, displayName: Identifiers.domainDisplayName)
        }
        guard state == .registering else { return }
        switch outcome {
        case .ready(let report):
            lastRegisterReport = report
            setState(.running(lastSync: lastSync))
            await signalWorkingSet()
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

    /// One `fileproviderd` operation at a time (lesson 7).
    private func serialized<T>(_ operation: @escaping @MainActor () async -> T) async -> T {
        let previous = domainTail
        let task = Task { @MainActor () -> T in
            await previous?.value
            return await operation()
        }
        domainTail = Task { _ = await task.value }
        return await task.value
    }

    // MARK: Polling

    func syncNow() {
        guard state.polls else { return }
        scheduler.pollNow()
    }

    func setPollInterval(_ seconds: Int) {
        let clamped = PollScheduler.clamp(seconds)
        if var config = deps.accounts.loadConfig() {
            config.pollIntervalSeconds = clamped
            do {
                try deps.accounts.saveConfig(config)
            } catch {
                deps.log.warn("cannot save the poll interval: \(reasonName(error))")
            }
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
        let domainReady = !registrationPending
        if domainReady {
            setState(.running(lastSync: lastSync))
            if summary.journalAdded > 0 {
                await signalWorkingSet()
            }
        }
        do {
            if let found = try await core.reconcileIfDue(), found > 0 {
                deps.log.warn("reconcile found \(found) changes that polling missed")
                if domainReady {
                    await signalWorkingSet()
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
        guard let core = error as? CoreError else {
            deps.log.warn("poll failed: \(reasonName(error))")
            return
        }
        switch core {
        case .ServerUnreachable:
            setState(.error(.unreachable))
        case .NotAuthenticated, .OtpRequired, .OtpInvalid:
            setState(.needsSignIn)
        case .RelayConsentRequired:
            prompt = .running
            setState(.needsRelayConsent)
        case .CertificateUntrusted(let sha256):
            prompt = .running
            setState(.needsCertificateTrust(expected: nil, actual: sha256))
        case .CertificateChanged(let expected, let actual):
            prompt = .running
            setState(.needsCertificateTrust(expected: expected, actual: actual))
        default:
            deps.log.warn("poll failed: \(variantName(core))")
        }
    }

    private func signalWorkingSet() async {
        do {
            try await deps.domains.signalWorkingSet(Identifiers.domainID)
        } catch {
            deps.log.info("signalEnumerator failed: \(reasonName(error))")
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

    // MARK: Sign-out

    /// Stops polling, logs out, removes the domain and every local copy of the account.
    func signOut() async {
        guard state != .signingOut else { return }
        epoch += 1
        enableWatch?.cancel()
        setState(.signingOut)
        await scheduler.waitForInFlight()
        if let core {
            await core.shutdown()
        }
        core = nil
        let outcome = await removeDomain()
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
        finishRemoval(await removeDomain())
    }

    private func removeDomain() async -> DomainRegistrar.RemoveOutcome {
        await serialized { [registrar] in
            await registrar.remove(Identifiers.domainID, displayName: Identifiers.domainDisplayName)
        }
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

    /// The menu window appeared: the transfer rates are sampled until `menuClosed`.
    func menuOpened() {
        guard !menuIsOpen else { return }
        menuIsOpen = true
        meter.start()
    }

    func menuClosed() {
        guard menuIsOpen else { return }
        meter.stop()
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

    // MARK: State

    var isSignedIn: Bool {
        switch state {
        case .signedOut, .signingOut, .error(.removeFailed): false
        default: true
        }
    }

    /// What the menu shows above the actions.
    var statusLines: [String] {
        var lines: [String]
        switch state {
        case .signedOut: lines = ["尚未登入"]
        case .needsSignIn: lines = ["請重新登入"]
        case .registering: lines = ["正在準備 Finder 裡的 Synonym…"]
        case .needsEnable: lines = ["需要啟用 Synonym"]
        case .running(let lastSync):
            lines = [lastSync.map { "已同步（\($0.formatted(date: .omitted, time: .shortened))）" } ?? "已連線"]
        case .offline: lines = ["離線"]
        case .needsRelayConsent: lines = ["需要你的同意"]
        case .needsCertificateTrust: lines = ["憑證需要確認"]
        case .signingOut: lines = ["正在登出…"]
        case .error(.unreachable): lines = ["無法連線"]
        case .error(.registerFailed): lines = ["無法在 Finder 裡加入 Synonym"]
        case .error(.removeFailed): lines = ["domain 移除失敗"]
        }
        guard state.polls else { return lines }
        if let route {
            lines.append(route.statusLine)
        }
        if menuIsOpen {
            lines.append(TrafficRateText.line(trafficRate))
        }
        return lines
    }

    private func setState(_ new: HostState) {
        if state != new {
            state = new
        }
        let awaitingFirstPoll = registrationPending && new == .registering
        if mode == .interactive, new.polls || awaitingFirstPoll {
            scheduler.activate()
        } else {
            scheduler.deactivate()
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
