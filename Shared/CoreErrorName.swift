extension CoreError {
    /// The Rust variant name, without associated values: safe for public logs.
    public var variantName: String {
        switch self {
        case .NotAuthenticated: "NotAuthenticated"
        case .OtpRequired: "OtpRequired"
        case .OtpInvalid: "OtpInvalid"
        case .RelayConsentRequired: "RelayConsentRequired"
        case .CertificateUntrusted: "CertificateUntrusted"
        case .CertificateChanged: "CertificateChanged"
        case .ServerUnreachable: "ServerUnreachable"
        case .NotFound: "NotFound"
        case .NotAFile: "NotAFile"
        case .NotPermitted: "NotPermitted"
        case .AnchorExpired: "AnchorExpired"
        case .InvalidAnchor: "InvalidAnchor"
        case .Cancelled: "Cancelled"
        case .QuotaExceeded: "QuotaExceeded"
        case .IllegalName: "IllegalName"
        case .PermissionDenied: "PermissionDenied"
        case .UploadLocked: "UploadLocked"
        case .Api: "Api"
        case .Internal: "Internal"
        }
    }
}
