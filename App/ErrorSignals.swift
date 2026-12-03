import Foundation
import Shared

/// Which `signalErrorResolved` calls are due (spec 2611.0007,
/// "Error-resolved signals wait until the domain runs"). A request waits until the owner calls
/// `send`, which it does only while the domain is registered and connected.
@MainActor
final class ErrorSignals {
    private let domainOps: DomainOperations
    private var pending: Set<ResolvableError> = []
    private var connectionWasLost = false

    init(domainOps: DomainOperations) {
        self.domainOps = domainOps
    }

    func request(_ kind: ResolvableError) {
        pending.insert(kind)
    }

    /// A poll failed, or the network went away: the next successful poll is a recovery.
    func connectionLost() {
        connectionWasLost = true
    }

    /// A recovery, or an upload that the NAS still locked, asks the system to try again.
    func pollSucceeded(lockedIssue: Bool) {
        if connectionWasLost || lockedIssue {
            request(.serverUnreachable)
        }
        connectionWasLost = false
    }

    /// Each requested kind once, in the order of `ResolvableError`.
    func send() async {
        let kinds = ResolvableError.allCases.filter(pending.contains)
        pending = []
        for kind in kinds {
            await domainOps.signalErrorResolved(kind)
        }
    }

    /// The account is gone: nothing waits.
    func reset() {
        pending = []
        connectionWasLost = false
    }
}

extension ResolvableError {
    /// What 「重試」 signals for an issue; nil when the system tries again by itself.
    init?(retrying errorClass: ErrorClass) {
        switch errorClass {
        case .quota: self = .insufficientQuota
        case .illegalName, .permission: self = .cannotSynchronize
        case .locked: self = .serverUnreachable
        case .other: return nil
        }
    }
}
