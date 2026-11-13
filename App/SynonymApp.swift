import AppKit
import SwiftUI

struct SynonymApp: App {
    @StateObject private var controller: HostController
    @StateObject private var navigation: SettingsNavigation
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
        reopenHandler.reopened = { navigation.openRequests.send(nil) }
    }

    var body: some Scene {
        MenuBarExtra {
            MenuContent(controller: controller, navigation: navigation)
        } label: {
            MenuBarLabel(variant: MarkVariant(controller.state), navigation: navigation)
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView(controller: controller, navigation: navigation)
        }
    }
}
