import Foundation
import Shared

enum CertificateAction: Equatable {
    case trust, retry, cancel, signOut
}

extension HostState {
    static func prompt(for error: CoreError) -> HostState? {
        switch error {
        case .CertificateUntrusted(let sha256):
            .needsCertificateTrust(expected: nil, actual: sha256)
        case .CertificateChanged(let expected, let actual):
            .needsCertificateTrust(expected: expected, actual: actual)
        case .RelayConsentRequired:
            .needsRelayConsent
        default:
            nil
        }
    }

    init(_ attention: PendingAttention) {
        switch attention {
        case .relayConsent:
            self = .needsRelayConsent
        case .certificateUntrusted(let sha256):
            self = .needsCertificateTrust(expected: nil, actual: sha256)
        case .certificateChanged(let expected, let actual):
            self = .needsCertificateTrust(expected: expected, actual: actual)
        }
    }
}

enum PromptOrigin {
    case signIn(SignInDraft)
    case running

    func certificateActions(storedIsQuickConnect: @autoclosure () -> Bool) -> [CertificateAction] {
        switch self {
        case .signIn(let draft):
            return [draft.target.isQuickConnect ? .retry : .trust, .cancel]
        case .running:
            return [storedIsQuickConnect() ? .retry : .trust, .signOut]
        }
    }

    func target(stored: @autoclosure () -> ConnectTarget?) -> ConnectTarget? {
        switch self {
        case .signIn(let draft): draft.target
        case .running: stored()
        }
    }
}
