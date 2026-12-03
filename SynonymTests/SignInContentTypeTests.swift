import AppKit
import SwiftUI
import XCTest

/// The sign-in fields tell AppKit what they hold, so that password managers can fill them.
@MainActor
final class SignInContentTypeTests: XCTestCase {
    func testCredentialFieldsReachAppKitWithTheirContentTypes() async throws {
        let fields = VStack {
            CredentialFields(
                useQuickConnect: .constant(false),
                target: .constant(""),
                account: .constant(""),
                password: .constant(""),
                errors: [:],
                submit: {}
            )
        }
        let types = try await contentTypes(in: fields)
        XCTAssertEqual(types, [.URL, .username, .password])
    }

    func testOtpFieldReachesAppKitAsOneTimeCode() async throws {
        let fields = VStack {
            OtpFields(code: .constant(""), trustDevice: .constant(false), submit: {})
        }
        let types = try await contentTypes(in: fields)
        XCTAssertEqual(types, [.oneTimeCode])
    }

    /// The content types of the editable text fields, top to bottom, of the view hosted in a window that is never shown.
    private func contentTypes(in view: some View) async throws -> [NSTextContentType?] {
        _ = NSApplication.shared
        let host = NSHostingView(rootView: view.frame(width: 400))
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: host.fittingSize),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.close() }
        for _ in 0..<3 {
            try await Task.sleep(nanoseconds: 20_000_000)
            window.setContentSize(host.fittingSize)
            host.layoutSubtreeIfNeeded()
        }
        XCTAssertFalse(window.isVisible)
        return editableTextFields(in: host)
            .sorted { $0.convert($0.bounds, to: nil).maxY > $1.convert($1.bounds, to: nil).maxY }
            .map(\.contentType)
    }

    private func editableTextFields(in view: NSView) -> [NSTextField] {
        let own = (view as? NSTextField).map { $0.isEditable ? [$0] : [] } ?? []
        return own + view.subviews.flatMap(editableTextFields)
    }
}
