import SwiftUI

struct AdvancedTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.advanced.title) {
            EmptyView()
        }
    }
}
