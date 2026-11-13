import FileProvider
import Shared

/// `CoreError` → the `NSError` File Provider expects (spec 2611.0006, ErrorMapping table).
enum ErrorMapping {
    static func nsError(for error: Error) -> NSError {
        guard let core = error as? CoreError else {
            return error as NSError
        }
        switch core {
        case .NotAuthenticated, .OtpRequired, .OtpInvalid:
            return NSFileProviderError(.notAuthenticated) as NSError
        case .RelayConsentRequired, .ServerUnreachable, .CertificateUntrusted, .CertificateChanged, .UploadLocked:
            return NSFileProviderError(.serverUnreachable) as NSError
        case .QuotaExceeded:
            return NSFileProviderError(.insufficientQuota) as NSError
        case .IllegalName, .PermissionDenied:
            return NSFileProviderError(.cannotSynchronize) as NSError
        case .NotFound:
            return NSFileProviderError(.noSuchItem) as NSError
        case .AnchorExpired, .InvalidAnchor:
            return NSFileProviderError(.syncAnchorExpired) as NSError
        case .Cancelled:
            return NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError)
        case .NotPermitted, .NotAFile:
            return NSError(domain: NSCocoaErrorDomain, code: NSFeatureUnsupportedError)
        case .Api(let code, let api):
            return appError("NAS error \(code) from \(api)")
        case .Internal(let detail):
            return appError("internal error: \(detail)")
        }
    }

    /// What the HostApp must ask the user about; nil for every other error.
    static func attention(for error: Error) -> PendingAttention? {
        (error as? CoreError).flatMap { PendingAttention($0) }
    }

    /// Records a pending attention for the HostApp, then maps the error.
    static func report(_ error: Error, to accounts: PendingAttentionStoring?) -> NSError {
        if let attention = attention(for: error) {
            accounts?.savePendingAttention(attention)
        }
        return nsError(for: error)
    }

    private static func appError(_ description: String) -> NSError {
        NSError(domain: Identifiers.errorDomain, code: 1, userInfo: [NSLocalizedDescriptionKey: description])
    }
}
