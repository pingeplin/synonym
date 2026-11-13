import SwiftUI

struct GeneralTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.general.title) {
            SettingsRow(title: "輪詢週期", note: "每隔多久向 NAS 檢查變更。") {
                GeneralStepper(
                    text: "\(controller.pollInterval) 秒",
                    subject: "輪詢週期",
                    value: controller.pollInterval,
                    range: PollScheduler.intervalRange,
                    step: 10,
                    onChange: controller.setPollInterval
                )
            }
            SettingsRow(title: "登入時啟動", note: "登入 macOS 後自動開啟 Synonym。", isLast: true) {
                Toggle("登入時啟動", isOn: Binding(get: { controller.launchAtLogin }, set: { controller.setLaunchAtLogin($0) }))
                    .toggleStyle(GeneralSwitchStyle())
            }
        }
    }
}
