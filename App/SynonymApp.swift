import AppKit
import SwiftUI

struct SynonymApp: App {
    @StateObject private var controller: HostController

    init() {
        let controller = HostController(deps: .system())
        controller.start()
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { controller.willTerminate() }
        }
        _controller = StateObject(wrappedValue: controller)
    }

    var body: some Scene {
        MenuBarExtra {
            MenuContent(controller: controller)
        } label: {
            Image(systemName: MenuContent.symbol(for: controller.state))
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView(controller: controller)
        }
    }
}
