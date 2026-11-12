import FileProvider
import Shared
import os

enum ExtensionDiagnostics {
    static let log = Logger(subsystem: Identifiers.logSubsystem, category: "extension")

    /// Logs the variant, and for an unreachable direct target either that it went through the
    /// HostApp's relay or whether macOS denies this process the local network; then maps the
    /// error. Details stay private.
    static func report(_ error: Error, accounts: (AccountConfigStoring & PendingAttentionStoring)?, core: SynCore?) -> NSError {
        log.info("operation failed: \(variant(error), privacy: .public) \(String(describing: error), privacy: .private)")
        let target = accounts?.loadConfig()?.target
        if case .ServerUnreachable(let detail) = error as? CoreError, case .direct = target {
            log.info("unreachable direct target: kind=\(kind(of: detail), privacy: .public)")
        }
        switch UnreachableDiagnosis.plan(for: error, target: target, usesRelay: core?.usesRelay() ?? false) {
        case .viaRelay:
            log.info("unreachable direct target: via relay")
        case .checkLocalNetwork(let host, let port):
            Task {
                let denied = await LocalNetworkCheck().isDenied(host: host, port: port)
                log.info("unreachable direct target: localNetworkDenied=\(denied, privacy: .public)")
            }
        case .none:
            break
        }
        return ErrorMapping.report(error, to: accounts)
    }

    /// The leading words of an error detail, letters and spaces only, so no address can appear.
    private static func kind(of detail: String) -> String {
        let words = detail.prefix { $0.isLetter || $0 == " " || $0 == ":" }
        return String(words.filter { $0.isLetter || $0 == " " || $0 == ":" }.prefix(80))
    }

    /// The `CoreError` variant, or the error domain and code; never a message.
    static func variant(_ error: Error) -> String {
        if let core = error as? CoreError {
            return core.variantName
        }
        let ns = error as NSError
        return "\(ns.domain) \(ns.code)"
    }
}
