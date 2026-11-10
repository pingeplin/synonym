import SwiftUI

struct EnableExtensionView: View {
    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension")!

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("請在「系統設定 > 一般 > 登入項目與延伸功能 > File Providers」打開 Synonym。")
                .fixedSize(horizontal: false, vertical: true)
            Button("打開系統設定") { NSWorkspace.shared.open(Self.settingsURL) }
        }
    }
}
