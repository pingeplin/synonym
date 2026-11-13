import SwiftUI

struct SettingsView: View {
    @ObservedObject var controller: HostController
    @ObservedObject var navigation: SettingsNavigation

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            Divider().overlay(Palette.divider)
            page
        }
        .font(.system(size: 13))
        .foregroundStyle(Palette.text)
        .background(Palette.surface)
        .frame(width: 560, height: 400)
        .onAppear { NSApplication.shared.setActivationPolicy(.regular) }
        .onDisappear { NSApplication.shared.setActivationPolicy(.accessory) }
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(SettingsTab.allCases) { tab in
                Button { navigation.tab = tab } label: {
                    HStack(spacing: 8) {
                        Image(systemName: tab.symbol).frame(width: 16)
                        Text(tab.title).fontWeight(navigation.tab == tab ? .semibold : .regular)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 10)
                    .frame(height: 30)
                    .background(navigation.tab == tab ? Palette.selection : .clear, in: RoundedRectangle(cornerRadius: 7))
                    .contentShape(RoundedRectangle(cornerRadius: 7))
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(navigation.tab == tab ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 12)
        .frame(width: 168)
        .frame(maxHeight: .infinity)
        .background(Palette.sidebar)
    }

    @ViewBuilder
    private var page: some View {
        switch navigation.tab {
        case .account: AccountTab(controller: controller)
        case .general: GeneralTab(controller: controller)
        case .connection: ConnectionTab(controller: controller)
        case .advanced: AdvancedTab(controller: controller)
        case .about: AboutTab()
        }
    }
}

private extension SettingsTab {
    var symbol: String {
        switch self {
        case .account: "person"
        case .general: "slider.horizontal.3"
        case .connection: "point.topleft.down.to.point.bottomright.curvepath"
        case .advanced: "chevron.left.forwardslash.chevron.right"
        case .about: "info.circle"
        }
    }
}
