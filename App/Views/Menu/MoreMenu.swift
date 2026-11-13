import SwiftUI

/// The three-dot control at the end of the status row.
struct MoreMenu: View {
    let pauseAction: SyncPauseAction?
    let togglePause: () -> Void
    let openSettings: () -> Void
    let quit: () -> Void

    var body: some View {
        Menu {
            if let pauseAction {
                Button(pauseAction.title, action: togglePause)
                Divider()
            }
            Button("設定", action: openSettings)
            Button("結束", action: quit)
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 13, weight: .bold))
                .foregroundStyle(Palette.text)
                .frame(width: 26, height: 22)
                .contentShape(RoundedRectangle(cornerRadius: 6))
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel("更多選項")
    }
}
