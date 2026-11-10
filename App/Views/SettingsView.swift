import SwiftUI

struct SettingsView: View {
    @ObservedObject var controller: HostController

    var body: some View {
        Form {
            Stepper(
                "輪詢週期：\(controller.pollInterval) 秒",
                value: Binding(get: { controller.pollInterval }, set: { controller.setPollInterval($0) }),
                in: PollScheduler.intervalRange,
                step: 10
            )
            Toggle("登入時啟動", isOn: Binding(get: { controller.launchAtLogin }, set: { controller.setLaunchAtLogin($0) }))
            if controller.relayChoice != .ask {
                LabeledContent("Synology relay", value: controller.relayChoice == .allow ? "允許" : "不允許")
                Button("改回每次詢問") { controller.askBeforeRelay() }
            }
        }
        .padding()
        .frame(width: 360)
    }
}
