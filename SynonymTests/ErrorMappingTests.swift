import FileProvider
import Shared
import XCTest

final class ErrorMappingTests: XCTestCase {
    private let sha = String(repeating: "ab", count: 32)
    private let other = String(repeating: "cd", count: 32)

    private func fileProviderCode(_ code: NSFileProviderError.Code) -> (String, Int) {
        (NSFileProviderErrorDomain, code.rawValue)
    }

    /// One example of every variant. The switch has no `default`: a new variant does not compile
    /// until it has an example here and a row in each table below.
    private func example(_ variant: CoreError) -> CoreError {
        switch variant {
        case .NotAuthenticated, .OtpRequired, .OtpInvalid, .RelayConsentRequired, .NotFound, .NotAFile, .NotPermitted,
            .AnchorExpired, .InvalidAnchor, .Cancelled, .QuotaExceeded, .IllegalName, .PermissionDenied, .UploadLocked:
            variant
        case .CertificateUntrusted: .CertificateUntrusted(sha256: sha)
        case .CertificateChanged: .CertificateChanged(expected: sha, actual: other)
        case .ServerUnreachable: .ServerUnreachable(detail: "reset")
        case .Api: .Api(code: 1002, api: "SYNO.SynologyDrive.Files")
        case .Internal: .Internal(detail: "db")
        }
    }

    private var everyVariant: [CoreError] {
        [
            .NotAuthenticated, .OtpRequired, .OtpInvalid, .RelayConsentRequired,
            .CertificateUntrusted(sha256: ""), .CertificateChanged(expected: "", actual: ""), .ServerUnreachable(detail: ""),
            .NotFound, .NotAFile, .NotPermitted, .AnchorExpired, .InvalidAnchor, .Cancelled,
            .QuotaExceeded, .IllegalName, .PermissionDenied, .UploadLocked,
            .Api(code: 0, api: ""), .Internal(detail: ""),
        ].map(example)
    }

    func testX6EveryCoreErrorMapsAsTheTableSays() {
        let cocoa = NSCocoaErrorDomain
        let app = ("tech.radiw.synonym", 1)
        let table: [String: (String, Int)] = [
            "NotAuthenticated": fileProviderCode(.notAuthenticated),
            "OtpRequired": fileProviderCode(.notAuthenticated),
            "OtpInvalid": fileProviderCode(.notAuthenticated),
            "RelayConsentRequired": fileProviderCode(.serverUnreachable),
            "ServerUnreachable": fileProviderCode(.serverUnreachable),
            "CertificateUntrusted": fileProviderCode(.serverUnreachable),
            "CertificateChanged": fileProviderCode(.serverUnreachable),
            "UploadLocked": fileProviderCode(.serverUnreachable),
            "QuotaExceeded": fileProviderCode(.insufficientQuota),
            "IllegalName": fileProviderCode(.cannotSynchronize),
            "PermissionDenied": fileProviderCode(.cannotSynchronize),
            "NotFound": fileProviderCode(.noSuchItem),
            "AnchorExpired": fileProviderCode(.syncAnchorExpired),
            "InvalidAnchor": fileProviderCode(.syncAnchorExpired),
            "Cancelled": (cocoa, NSUserCancelledError),
            "NotPermitted": (cocoa, NSFeatureUnsupportedError),
            "NotAFile": (cocoa, NSFeatureUnsupportedError),
            "Api": app,
            "Internal": app,
        ]

        XCTAssertEqual(Set(everyVariant.map(\.variantName)).count, table.count)
        for error in everyVariant {
            let mapped = ErrorMapping.nsError(for: error)
            let expected = table[error.variantName]
            XCTAssertEqual(mapped.domain, expected?.0, error.variantName)
            XCTAssertEqual(mapped.code, expected?.1, error.variantName)
        }
    }

    func testX10EveryCoreErrorHasTheIssueClassOfTheTable() {
        let table: [String: IssueClassification] = [
            "QuotaExceeded": IssueClassification(errorClass: .quota),
            "IllegalName": IssueClassification(errorClass: .illegalName),
            "PermissionDenied": IssueClassification(errorClass: .permission),
            "UploadLocked": IssueClassification(errorClass: .locked),
            "Api": IssueClassification(errorClass: .other, nasCode: 1002),
            "Internal": IssueClassification(errorClass: .other),
            "NotPermitted": IssueClassification(errorClass: .other),
            "NotAFile": IssueClassification(errorClass: .other),
        ]

        for error in everyVariant {
            XCTAssertEqual(IssueClassification(error), table[error.variantName], error.variantName)
        }
    }

    func testX10ApiKeepsItsOwnNasCode() {
        let issue = IssueClassification(CoreError.Api(code: 7, api: "SYNO.SynologyDrive.Files"))

        XCTAssertEqual(issue?.nasCode, 7)
    }

    func testX10EachErrorClassSuggestsItsAction() {
        let expected: [ErrorClass: IssueAction] = [
            .quota: .retry, .illegalName: .rename, .permission: .reveal, .locked: .reveal, .other: .reveal,
        ]

        XCTAssertEqual(expected.count, ErrorClass.allCases.count)
        for errorClass in ErrorClass.allCases {
            XCTAssertEqual(errorClass.suggestedAction, expected[errorClass], errorClass.rawValue)
            XCTAssertEqual(IssueClassification(errorClass: errorClass).action, expected[errorClass], errorClass.rawValue)
        }
    }

    func testX6ApiDescriptionHasCodeAndApi() {
        let mapped = ErrorMapping.nsError(for: CoreError.Api(code: 1002, api: "SYNO.SynologyDrive.Files"))

        XCTAssertTrue(mapped.localizedDescription.contains("1002"))
        XCTAssertTrue(mapped.localizedDescription.contains("SYNO.SynologyDrive.Files"))
    }

    func testX7OnlyRelayAndCertificateErrorsLeaveAPendingAttention() {
        let expected: [(CoreError, PendingAttention?)] = [
            (.RelayConsentRequired, .relayConsent),
            (.CertificateUntrusted(sha256: sha), .certificateUntrusted(sha256: sha)),
            (.CertificateChanged(expected: sha, actual: other), .certificateChanged(expected: sha, actual: other)),
            (.ServerUnreachable(detail: "x"), nil),
            (.NotAuthenticated, nil),
            (.Api(code: 1, api: "a"), nil),
            (.Internal(detail: "x"), nil),
            (.NotFound, nil),
            (.QuotaExceeded, nil),
            (.IllegalName, nil),
            (.PermissionDenied, nil),
            (.UploadLocked, nil),
        ]

        for (error, attention) in expected {
            let accounts = FakeAccounts()
            _ = ErrorMapping.report(error, to: accounts)
            XCTAssertEqual(accounts.pendingAttention, attention, "\(error)")
        }
    }
}
