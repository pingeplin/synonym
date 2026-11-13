import Foundation

/// What the issue list records for a failed operation (spec 2611.0006, ErrorMapping table).
public struct IssueClassification: Equatable, Sendable {
    public let errorClass: ErrorClass
    /// Only for a NAS code that has no class of its own.
    public let nasCode: Int64?
    public let action: IssueAction

    public init(errorClass: ErrorClass, nasCode: Int64? = nil) {
        self.errorClass = errorClass
        self.nasCode = nasCode
        action = errorClass.suggestedAction
    }

    /// nil when the error is not an issue of one item: a cancel, the state of the account or
    /// of the connection, or an error that the system resolves by itself.
    public init?(_ error: CoreError) {
        switch error {
        case .QuotaExceeded:
            self.init(errorClass: .quota)
        case .IllegalName:
            self.init(errorClass: .illegalName)
        case .PermissionDenied:
            self.init(errorClass: .permission)
        case .UploadLocked:
            self.init(errorClass: .locked)
        case .Api(let code, _):
            self.init(errorClass: .other, nasCode: code)
        case .Internal, .NotPermitted, .NotAFile:
            self.init(errorClass: .other)
        case .Cancelled,
            .NotAuthenticated, .OtpRequired, .OtpInvalid,
            .ServerUnreachable, .RelayConsentRequired, .CertificateUntrusted, .CertificateChanged,
            .NotFound, .AnchorExpired, .InvalidAnchor:
            return nil
        }
    }
}

extension ErrorClass {
    public var suggestedAction: IssueAction {
        switch self {
        case .quota: .retry
        case .illegalName: .rename
        case .permission, .locked, .other: .reveal
        }
    }
}
