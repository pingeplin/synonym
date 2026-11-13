import SwiftUI

struct GeneralTab: View {
    @ObservedObject var controller: HostController

    var body: some View {
        SettingsPage(title: SettingsTab.general.title) {
            SettingsRow(title: "輪詢週期", note: "每隔多久向 NAS 檢查變更。") {
                Stepper(
                    "\(controller.pollInterval) 秒",
                    value: Binding(get: { controller.pollInterval }, set: { controller.setPollInterval($0) }),
                    in: PollScheduler.intervalRange,
                    step: 10
                )
            }
            SettingsRow(title: "登入時啟動", note: "登入 macOS 後自動開啟 Synonym。", isLast: true) {
                Toggle("登入時啟動", isOn: Binding(get: { controller.launchAtLogin }, set: { controller.setLaunchAtLogin($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
            }
        }
    }
}
