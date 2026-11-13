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
}
