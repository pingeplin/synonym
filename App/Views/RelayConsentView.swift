import SwiftUI

struct RelayConsentView: View {
    @ObservedObject var controller: HostController

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(HostStatusText.relayConsent)
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button("允許") { Task { await controller.answerRelay(allow: true) } }
                    .buttonStyle(.synonymPrimary)
                Button("不允許") { Task { await controller.answerRelay(allow: false) } }
                    .buttonStyle(.synonymSecondary)
            }
        }
    }
}
