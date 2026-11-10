import Foundation
import Shared

/// Command-line actions for `scripts/e2e.sh` (spec 2611.0007). Each writes one result line to
/// `cli-result.txt`; none runs the start-up steps. Only `serve` keeps running (spec 2611.0008).
enum HostCommand: Equatable {
    #if DEBUG
    case devSignIn
    case serve
    #endif
    case poll
    case domainPath
    case status
    case removeDomain
    case signOut
    case unrecognized(String)

    /// nil when no argument starts with `--`: the app starts normally.
    init?(arguments: [String]) {
        guard let argument = arguments.first(where: { $0.hasPrefix("--") }) else {
            return nil
        }
        switch argument {
        #if DEBUG
        case "--dev-sign-in": self = .devSignIn
        case "--serve": self = .serve
        #endif
        case "--poll": self = .poll
        case "--domain-path": self = .domainPath
        case "--status": self = .status
        case "--remove-domain": self = .removeDomain
        case "--sign-out": self = .signOut
        default: self = .unrecognized(String(argument.dropFirst(2)))
        }
    }

    var action: String {
        switch self {
        #if DEBUG
        case .devSignIn: "dev-sign-in"
        case .serve: "serve"
        #endif
        case .poll: "poll"
        case .domainPath: "domain-path"
        case .status: "status"
        case .removeDomain: "remove-domain"
        case .signOut: "sign-out"
        case .unrecognized(let action): action
        }
    }

    /// `serve` writes its result when the relay is ready, and nothing when it stops.
    var writesResultAtEnd: Bool {
        #if DEBUG
        if self == .serve {
            return false
        }
        #endif
        return true
    }
}

@MainActor
struct HostCommandRunner {
    let deps: HostDependencies
    let files: GroupFiles
    /// `--serve` runs until this returns. Production: until SIGTERM.
    let waitForStop: @Sendable () async -> Void

    /// Runs the action and writes its result line; returns the line.
    @discardableResult
    func run(_ command: HostCommand) async -> String {
        let line = await execute(command)
        if command.writesResultAtEnd {
            write(line)
        }
        return line
    }

    @discardableResult
    private func write(_ line: String) -> String {
        do {
            try files.writeResult(line)
        } catch {
            FileHandle.standardError.write(Data("cannot write \(GroupFiles.resultName): \(reasonName(error))\n".utf8))
        }
        return line
    }

    private func execute(_ command: HostCommand) async -> String {
        let action = command.action
        switch command {
        #if DEBUG
        case .devSignIn: return await devSignIn()
        case .serve: return await serve()
        #endif
        case .poll: return await poll()
        case .domainPath: return await domainPath()
        case .status: return await status()
        case .removeDomain: return await removeDomain()
        case .signOut: return await signOut()
        case .unrecognized: return "ERROR \(action) unrecognized"
        }
    }

    #if DEBUG
    /// The UI sign-in flow with the test account from `dev-credentials.env`, which is deleted
    /// as soon as it is read.
    private func devSignIn() async -> String {
        guard let text = files.takeDevCredentials() else {
            return "ERROR dev-sign-in missingCredentials"
        }
        guard let credentials = DevCredentials(parsing: text) else {
            return "ERROR dev-sign-in invalidCredentials"
        }
        guard !credentials.isIPv6 else {
            return "ERROR dev-sign-in ipv6Unsupported"
        }
        let controller = HostController(deps: deps, mode: .commandLine)
        await controller.signIn(draft: SignInDraft(
            target: .direct(host: credentials.host, port: credentials.port, trustedSha256: credentials.sha256),
            account: credentials.account,
            password: credentials.password,
            relayChoice: .ask
        ))
        let line: String
        switch controller.state {
        case .running:
            let report = controller.lastRegisterReport ?? RegisterReport(retries: 0, waited: 0)
            line = "OK dev-sign-in retries=\(report.retries) waited=\(report.waited)"
        case .needsEnable:
            line = "ERROR dev-sign-in user-disabled"
        case .error(.registerFailed(let retries, let waited)):
            line = "ERROR dev-sign-in registerFailed retries=\(retries) waited=\(waited)"
        default:
            let reason = controller.lastFailure.map(reasonName) ?? "failed"
            if case .ServerUnreachable = controller.lastFailure as? CoreError, await deps.localNetwork.isDenied(host: credentials.host, port: credentials.port) {
                line = "ERROR dev-sign-in LocalNetworkDenied"
            } else {
                line = "ERROR dev-sign-in \(reason)"
            }
        }
        await controller.shutdownCore()
        return line
    }

    /// Only the relay, with the stored account's core as its allow-list, until `waitForStop`
    /// returns. No domain, polling or login item. The result is written once the relay is ready;
    /// at the end nothing is written, because scripts/e2e.sh may be running another action then.
    private func serve() async -> String {
        guard let config = deps.accounts.loadConfig(),
              let secrets = (try? deps.accounts.loadSecrets(account: config.account)) ?? nil
        else {
            return write("ERROR serve NotAuthenticated")
        }
        let core: CoreFacade
        do {
            core = try deps.factory.make(config: config.coreConfig(storePath: deps.storePath), secrets: secrets)
        } catch {
            return write("ERROR serve \(reasonName(error))")
        }
        files.deleteServeLog()
        do {
            _ = try await deps.relay.start(targets: CoreRelayTargets(core: core))
        } catch {
            await core.shutdown()
            return write("ERROR serve relayFailed")
        }
        let line = write("OK serve pid=\(getpid())")
        await waitForStop()
        deps.relay.stop()
        await core.shutdown()
        return line
    }
    #endif

    private func poll() async -> String {
        guard let config = deps.accounts.loadConfig(),
              let secrets = (try? deps.accounts.loadSecrets(account: config.account)) ?? nil
        else {
            return "ERROR poll NotAuthenticated"
        }
        let core: CoreFacade
        do {
            core = try deps.factory.make(config: config.coreConfig(storePath: deps.storePath), secrets: secrets)
        } catch {
            return "ERROR poll \(reasonName(error))"
        }
        let line: String
        do {
            let summary = try await core.pollOnce()
            if summary.journalAdded > 0 {
                do {
                    try await deps.domains.signalWorkingSet(Identifiers.domainID)
                } catch {
                    deps.log.info("signalEnumerator failed: \(reasonName(error))")
                }
            }
            line = "OK poll journal_added=\(summary.journalAdded)"
        } catch {
            line = "ERROR poll \(reasonName(error))"
        }
        await core.shutdown()
        return line
    }

    private func isRegistered() async -> Bool {
        (try? await deps.domains.domainIDs())?.contains(Identifiers.domainID) ?? false
    }

    private func domainPath() async -> String {
        guard await isRegistered() else {
            return "ERROR domain-path notRegistered"
        }
        do {
            return "OK domain-path \(try await deps.domains.userVisibleURL(Identifiers.domainID).path)"
        } catch {
            return "ERROR domain-path \(reasonName(error))"
        }
    }

    private func status() async -> String {
        let config = deps.accounts.loadConfig()
        let secrets = config.flatMap { (try? deps.accounts.loadSecrets(account: $0.account)) ?? nil }
        let registered = await isRegistered()
        var enabled = "unknown"
        if registered, let value = try? await deps.domains.isUserEnabled(Identifiers.domainID) {
            enabled = String(value)
        }
        let account = secrets == nil ? "absent" : "present"
        return "OK status account=\(account) domain=\(registered ? "present" : "absent") userEnabled=\(enabled)"
    }

    private func removeDomain() async -> String {
        let registrar = DomainRegistrar(domains: deps.domains, probe: deps.probe, sleeper: deps.sleeper, log: deps.log)
        switch await registrar.remove(Identifiers.domainID, displayName: Identifiers.domainDisplayName) {
        case .removed(let report):
            return "OK remove-domain recoveries=\(report.recoveries) waited=\(report.waited)"
        case .failed(let failure):
            return "ERROR remove-domain \(Self.describe(failure))"
        }
    }

    private func signOut() async -> String {
        let account = deps.accounts.loadConfig()?.account
        let controller = HostController(deps: deps, mode: .commandLine)
        controller.loadStoredCore()
        await controller.signOut()
        if let failure = controller.lastRemoveFailure {
            return "ERROR sign-out \(Self.describe(failure))"
        }
        let left = account.flatMap { (try? deps.accounts.loadSecrets(account: $0)) ?? nil }
        return left == nil ? "OK sign-out keychain=absent" : "ERROR sign-out keychain=present"
    }

    private static func describe(_ failure: DomainRegistrar.RemoveFailure) -> String {
        "removeFailed recoveries=\(failure.recoveries) waited=\(failure.waited) listed=\(failure.listed) folder=\(failure.folder)"
    }
}

#if DEBUG
/// `--serve`: the allow-list of the core built from the stored account.
final class CoreRelayTargets: RelayTargetSource, @unchecked Sendable {
    private let core: CoreFacade

    init(core: CoreFacade) {
        self.core = core
    }

    func relayTargets() async -> [RelayTarget] {
        await core.relayTargets()
    }
}

/// `KEY=value` lines: HM_TEST_ACCOUNT, HM_TEST_PASSWORD, HM_TEST_BASE_URL, HM_TEST_CERT_SHA256.
struct DevCredentials {
    let account: String
    let password: String
    let host: String
    let port: UInt16
    /// 64 lowercase hex digits.
    let sha256: String

    init?(parsing text: String) {
        var values: [String: String] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            guard let equals = line.firstIndex(of: "=") else { continue }
            let key = line[..<equals].trimmingCharacters(in: .whitespaces)
            values[key] = String(line[line.index(after: equals)...])
        }
        guard let account = values["HM_TEST_ACCOUNT"], !account.isEmpty,
              let password = values["HM_TEST_PASSWORD"], !password.isEmpty,
              let base = values["HM_TEST_BASE_URL"].flatMap(URL.init(string:)),
              let host = base.host, !host.isEmpty,
              let port = base.port ?? Self.defaultPort(scheme: base.scheme),
              let fingerprint = values["HM_TEST_CERT_SHA256"]
        else {
            return nil
        }
        let hex = fingerprint.filter(\.isHexDigit).lowercased()
        guard hex.count == 64, let port = UInt16(exactly: port), port > 0 else {
            return nil
        }
        self.account = account
        self.password = password
        self.host = host
        self.port = port
        sha256 = hex
    }

    /// The relay cannot carry an IPv6 literal (spec 2611.0008). Foundation may return the host
    /// with or without brackets.
    var isIPv6: Bool {
        host.contains(":")
    }

    private static func defaultPort(scheme: String?) -> Int? {
        switch scheme {
        case "https": 443
        case "http": 80
        default: nil
        }
    }
}
#endif
