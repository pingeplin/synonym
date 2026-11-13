import AppKit
import SwiftUI

extension SettingsNavigation {
    /// Selects `tab`, then opens the Settings window in front of other apps.
    func show(_ tab: SettingsTab, with openSettings: OpenSettingsAction) {
        self.tab = tab
        NSApplication.shared.activate(ignoringOtherApps: true)
        openSettings()
    }
}
