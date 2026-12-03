import SwiftUI

struct SettingsView: View {
    @ObservedObject var controller: HostController
    @ObservedObject var navigation: SettingsNavigation
    let updates: UpdateModel

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            Divider().overlay(Palette.divider)
            page
        }
        .font(.system(size: 13))
        .foregroundStyle(Palette.text)
        .background(Palette.surface)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .ignoresSafeArea(.container, edges: .top)
        .frame(width: Self.size.width, height: Self.size.height - Self.titleBarHeight)
        .background(FullHeightWindowChrome())
        .toolbar(removing: .title)
        .toolbarBackgroundVisibility(.hidden, for: .windowToolbar)
    }

    /// The whole window, title bar included. The content fills it; SwiftUI adds the title bar's
    /// height to the content's, so the content asks for that much less.
    private static let size = CGSize(width: 560, height: 400)
    private static let titleBarHeight: CGFloat = 32

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(shownTabs) { tab in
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
                .focusEffectDisabled()
                .accessibilityAddTraits(navigation.tab == tab ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .padding(.top, 40)
        .padding(.bottom, 12)
        .frame(width: 168)
        .frame(maxHeight: .infinity)
        .background(Palette.sidebar)
    }

    private var shownTabs: [SettingsTab] {
        SettingsTab.shown(hasIssues: !controller.activityDigest.issues.isEmpty, selected: navigation.tab)
    }

    @ViewBuilder
    private var page: some View {
        switch navigation.tab {
        case .account: AccountTab(controller: controller)
        case .general: GeneralTab(controller: controller)
        case .connection: ConnectionTab(controller: controller)
        case .advanced: AdvancedTab(controller: controller)
        case .issues: IssuesTab(controller: controller)
        case .about: AboutTab(updates: updates)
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
        case .issues: "exclamationmark.triangle"
        case .about: "info.circle"
        }
    }
}
