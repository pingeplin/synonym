import AppKit
import SwiftUI

struct SynonymApp: App {
    @StateObject private var controller: HostController
    @StateObject private var navigation = SettingsNavigation()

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
            MenuContent(controller: controller, navigation: navigation)
        } label: {
            Image(nsImage: MarkImage.template(MarkVariant(controller.state)))
                .accessibilityLabel("Synonym")
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView(controller: controller, navigation: navigation)
        }
    }
}
