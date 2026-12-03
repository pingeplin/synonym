import Combine
import SwiftUI
import XCTest

/// Writes PNG renders of the real menu and Settings views, light and dark, to `SYNONYM_RENDER_DIR`.
/// Skipped without that variable. `xcodebuild` passes it to the tests only with a prefix:
/// `TEST_RUNNER_SYNONYM_RENDER_DIR=<folder> xcodebuild test -only-testing:SynonymTests/ScreenRenderTests …`
@MainActor
final class ScreenRenderTests: XCTestCase {
    private static let directoryVariable = "SYNONYM_RENDER_DIR"

    private var renderer: ScreenRenderer!

    override func setUpWithError() throws {
        guard let path = ProcessInfo.processInfo.environment[Self.directoryVariable], !path.isEmpty else {
            throw XCTSkip("Set \(Self.directoryVariable) to render the screens.")
        }
        renderer = try ScreenRenderer(directory: URL(fileURLWithPath: path, isDirectory: true))
    }

    func testMenuInEachState() async throws {
        let states: [ScreenState] = [
            .signedOut, .running, .needsSignIn, .needsEnable, .needsRelayConsent, .needsCertificateTrust,
            .registering, .unreachable, .registerFailed, .removeFailed, .offline, .paused,
        ]
        for state in states {
            let h = Harness()
            await state.arrange(h)
            try await render(MenuContent(controller: h.controller, navigation: SettingsNavigation()), name: "menu-\(state.name)")
        }
    }

    func testMenuWithTransfersAndIssues() async throws {
        let states: [ScreenState] = [.syncing, .syncingWithIssues, .recent, .recentWithIssues, .issues]
        for state in states {
            let h = Harness()
            await state.arrange(h)
            try await render(MenuContent(controller: h.controller, navigation: SettingsNavigation()), name: "menu-\(state.name)")
        }
    }

    func testIssuesTab() async throws {
        try await renderSettings(.issues, tab: .issues, name: "settings-issues-board")
        try await renderSettings(.manyIssues, tab: .issues, name: "settings-issues-many")
        try await renderSettings(.issues, tab: .account, name: "settings-account-with-issues")
    }

    func testEachMenuBarMark() async throws {
        for variant in MarkVariant.allCases {
            let mark = MarkView(variant: variant, side: 72)
                .foregroundStyle(Palette.text)
                .padding(12)
                .background(Palette.surface)
            try await render(mark, name: "mark-\(variant)")
        }
    }

    func testAdvancedTabWhenPaused() async throws {
        try await renderSettings(.paused, tab: .advanced, name: "settings-advanced-paused")
    }

    func testEachSettingsTabWhenSignedIn() async throws {
        for tab in SettingsTab.allCases {
            try await renderSettings(.relayAllowed, tab: tab, name: "settings-\(tab.rawValue)")
        }
    }

    func testAccountTabInEachState() async throws {
        let states: [ScreenState] = [
            .signedOut, .signInFailed, .otp, .certificatePrompt, .needsRelayConsent, .needsSignIn, .needsCertificateTrust,
        ]
        for state in states {
            try await renderSettings(state, tab: .account, name: "settings-account-\(state.name)")
        }
    }

    func testAccountTabWithEachStorageRow() async throws {
        let states: [ScreenState] = [
            .storage("quota", quotaMb: 4_194_304, usedMb: 1_258_291),
            .storage("quota-unused", quotaMb: 1024, usedMb: 0),
            .storage("quota-full", quotaMb: 1024, usedMb: 2048),
            .storage("unlimited", quotaMb: 0, usedMb: 1_258_291),
            .storage("unlimited-unknown", quotaMb: 0, usedMb: 0),
        ]
        for state in states {
            try await renderSettings(state, tab: .account, name: "settings-account-\(state.name)")
        }
    }

    func testAdvancedTabWhenSignedOut() async throws {
        try await renderSettings(.signedOut, tab: .advanced, name: "settings-advanced-signedOut")
    }

    func testSignInPaneWhileASignInRuns() async throws {
        let h = Harness()
        let pane = SignInView(controller: h.controller, reauthenticate: false, busy: .constant(true))
            .font(.system(size: 13))
            .foregroundStyle(Palette.text)
            .padding(24)
            .frame(width: 392)
            .background(Palette.surface)
        try await render(pane, name: "signin-busy")
    }

    func testAboutTabInEachUpdateState() async throws {
        let release = UpdateRelease(version: "0.2.0", page: URL(string: "https://example.com"))
        let steps: [(String, (UpdateModel) -> Void)] = [
            ("dev", { _ in }),
            ("checking", { $0.check() }),
            ("up-to-date", { $0.check(); $0.notFound() }),
            ("available", { $0.check(); $0.found(release, downloaded: false) { _ in } }),
            ("downloading", { m in
                m.check(); m.found(release, downloaded: false) { _ in }
                m.downloadStarted {}; m.expectedLength(100); m.received(42)
            }),
            ("ready", { $0.check(); $0.found(release, downloaded: true) { _ in } }),
            ("waiting", { $0.check(); $0.found(release, downloaded: true) { _ in } }),
            ("failed", { $0.check(); $0.failed("找不到更新來源。") }),
        ]
        for (name, arrange) in steps {
            let updates = UpdateModel(
                engine: name == "dev" ? nil : FakeUpdateEngine(), currentVersion: "0.1.0", transferring: Just(name == "waiting")
            )
            arrange(updates)
            try await renderSettings(.relayAllowed, tab: .about, name: "settings-about-\(name)", updates: updates)
        }
    }

    private func renderSettings(
        _ state: ScreenState, tab: SettingsTab, name: String,
        updates: UpdateModel? = nil
    ) async throws {
        let h = Harness()
        await state.arrange(h)
        let navigation = SettingsNavigation()
        navigation.tab = tab
        let updates = updates ?? UpdateModel(engine: nil, currentVersion: "0.1.0")
        try await render(SettingsView(controller: h.controller, navigation: navigation, updates: updates), name: name)
    }

    private func render(_ view: some View, name: String) async throws {
        let files = try await renderer.render(view, name: name)
        XCTAssertNotEqual(files[.light], files[.dark], "\(name): the light and dark renders are the same")
    }
}
