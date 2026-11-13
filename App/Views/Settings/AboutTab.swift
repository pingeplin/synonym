import SwiftUI

struct AboutTab: View {
    var body: some View {
        SettingsPage(title: SettingsTab.about.title) {
            HStack(spacing: 14) {
                AboutIcon()
                VStack(alignment: .leading, spacing: 2) {
                    Text("Synonym").font(.system(size: 24, weight: .medium, design: .serif))
                    Text("版本 \(Bundle.main.shortVersion)")
                        .monospacedDigit()
                        .foregroundStyle(Palette.secondaryText)
                }
            }
            .padding(.vertical, 16)
            Divider().overlay(Palette.divider)
            Text("非官方的 Synology Drive 用戶端，macOS 專用。與 Synology Inc. 沒有關係。")
                .foregroundStyle(Palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 12)
        }
    }
}

private extension Bundle {
    var shortVersion: String {
        object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—"
    }
}
