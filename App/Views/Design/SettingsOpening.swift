import AppKit
import SwiftUI

extension SettingsNavigation {
    /// Selects `tab`, closes the menu, then opens the Settings window in front of other apps.
    /// Without the activation an accessory app opens the window behind the front app
    /// (measured on macOS 26.7 with a probe app, 2026-11-13).
    func show(_ tab: SettingsTab, with openSettings: OpenSettingsAction, closing dismiss: DismissAction) {
        self.tab = tab
        dismiss()
        NSApplication.shared.activate(ignoringOtherApps: true)
        openSettings()
    }

    /// Opens the Settings window in front of other apps; `tab` nil keeps the current tab.
    func show(_ tab: SettingsTab?, with openSettings: OpenSettingsAction) {
        if let tab {
            self.tab = tab
        }
        NSApplication.shared.activate(ignoringOtherApps: true)
        openSettings()
    }
}

/// The menu-bar icon. It also opens the Settings window on a request from outside a view.
struct MenuBarLabel: View {
    let variant: MarkVariant
    @ObservedObject var navigation: SettingsNavigation
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        Image(nsImage: MarkImage.template(variant))
            .accessibilityLabel("Synonym")
            .onReceive(navigation.openRequests) { navigation.show($0, with: openSettings) }
    }
}

/// Opening Synonym again while it runs (a click on its Dock icon) shows the Settings window.
/// The menu-bar icon can be hidden behind the notch, so the Dock icon is the entry that is
/// always there.
final class ReopenHandler: NSObject, NSApplicationDelegate {
    var reopened: () -> Void = {}

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        reopened()
        return false
    }
}
