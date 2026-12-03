import Combine
import AppKit
import SwiftUI

struct SynonymApp: App {
    @StateObject private var controller: HostController
    @StateObject private var navigation: SettingsNavigation
    @StateObject private var updates: UpdateModel
    @NSApplicationDelegateAdaptor private var reopenHandler: ReopenHandler

    init() {
        let navigation = SettingsNavigation()
        _navigation = StateObject(wrappedValue: navigation)
        let notifier = SystemNotifier(center: SystemNotificationCenter(), log: OSHostLogger())
        notifier.onOpen { navigation.openRequests.send($0.settingsTab) }
        let controller = HostController(deps: .system(notifier: notifier))
        controller.start()
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { controller.willTerminate() }
        }
        _controller = StateObject(wrappedValue: controller)
        _updates = StateObject(wrappedValue: Self.makeUpdates(transferring: controller.$activityDigest.map { !$0.activeTransfers.isEmpty }))
        reopenHandler.reopened = { navigation.openRequests.send(nil) }
    }

    /// The Debug build never updates itself, so it never turns into the release app.
    private static func makeUpdates(transferring: some Publisher<Bool, Never>) -> UpdateModel {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—"
        #if DEBUG
        return UpdateModel(engine: nil, currentVersion: version, transferring: transferring)
        #else
        let engine = SparkleUpdates()
        let updates = UpdateModel(engine: engine, currentVersion: version, transferring: transferring)
        engine.start(reportingTo: updates)
        return updates
        #endif
    }

    var body: some Scene {
        MenuBarExtra {
            MenuContent(controller: controller, navigation: navigation)
        } label: {
            MenuBarLabel(variant: controller.markVariant, navigation: navigation)
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView(controller: controller, navigation: navigation, updates: updates)
        }
    }
}
