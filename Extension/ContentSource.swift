import Foundation
import Shared

/// Produces file contents; diagnostic contents are computed on every call.
struct ContentSource: Sendable {
    static let missingSecret = "MISSING"

    let secret: SharedSecret

    func data(for content: StaticContent) async throws -> Data {
        switch content {
        case .text(let text):
            Data(text.utf8)
        case .keychainValue:
            Data(try secretValue().utf8)
        case .keychainValueDigest:
            Data(await digest(input: try secretValue()).utf8)
        }
    }

    private func secretValue() throws -> String {
        try secret.read() ?? Self.missingSecret
    }
}
