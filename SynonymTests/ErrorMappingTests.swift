import FileProvider
import Shared
import XCTest

final class ErrorMappingTests: XCTestCase {
    private let sha = String(repeating: "ab", count: 32)
    private let other = String(repeating: "cd", count: 32)

    private func fileProviderCode(_ code: NSFileProviderError.Code) -> (String, Int) {
        (NSFileProviderErrorDomain, code.rawValue)
    }

    func testX6EveryCoreErrorMapsAsTheTableSays() {
        let cocoa = NSCocoaErrorDomain
        let cases: [(CoreError, (String, Int))] = [
            (.NotAuthenticated, fileProviderCode(.notAuthenticated)),
            (.OtpRequired, fileProviderCode(.notAuthenticated)),
            (.OtpInvalid, fileProviderCode(.notAuthenticated)),
            (.RelayConsentRequired, fileProviderCode(.serverUnreachable)),
            (.ServerUnreachable(detail: "reset"), fileProviderCode(.serverUnreachable)),
            (.CertificateUntrusted(sha256: sha), fileProviderCode(.serverUnreachable)),
            (.CertificateChanged(expected: sha, actual: other), fileProviderCode(.serverUnreachable)),
            (.NotFound, fileProviderCode(.noSuchItem)),
            (.AnchorExpired, fileProviderCode(.syncAnchorExpired)),
            (.InvalidAnchor, fileProviderCode(.syncAnchorExpired)),
            (.Cancelled, (cocoa, NSUserCancelledError)),
            (.NotPermitted, (cocoa, NSFeatureUnsupportedError)),
            (.NotAFile, (cocoa, NSFeatureUnsupportedError)),
            (.Api(code: 1002, api: "SYNO.SynologyDrive.Files"), ("tech.radiw.synonym", 1)),
            (.Internal(detail: "db"), ("tech.radiw.synonym", 1)),
        ]

        for (error, (domain, code)) in cases {
            let mapped = ErrorMapping.nsError(for: error)
            XCTAssertEqual(mapped.domain, domain, "\(error)")
            XCTAssertEqual(mapped.code, code, "\(error)")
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
        ]

        for (error, attention) in expected {
            let accounts = FakeAccounts()
            _ = ErrorMapping.report(error, to: accounts)
            XCTAssertEqual(accounts.pendingAttention, attention, "\(error)")
        }
    }
}
