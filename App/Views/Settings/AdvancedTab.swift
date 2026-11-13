import SwiftUI

struct AdvancedTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.advanced.title) {
            SettingsRow(title: "檔案提供者延伸功能", note: "Finder 經由這個延伸功能讀寫檔案。", isLast: true) {
                AdvancedExtensionStatusView(status: AdvancedExtensionStatus(controller.state))
            }
        }
    }
}

private struct AdvancedExtensionStatusView: View {
    let status: AdvancedExtensionStatus

    var body: some View {
        HStack(spacing: 6) {
            StatusSign(tone: status.tone)
            Text(status.title)
        }
        .foregroundStyle(status.color)
        .accessibilityElement(children: .combine)
    }
}

private extension AdvancedExtensionStatus {
    var color: Color {
        switch self {
        case .running: Palette.ok
        case .needsEnable: Palette.warning
        case .preparing, .signedOut: Palette.secondaryText
        }
    }
}
