import SwiftUI

struct EnableExtensionView: View {
    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension")!

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("請在「系統設定」中打開 Synonym 的檔案提供者延伸功能。打開後，Synonym 會出現在 Finder 的側邊欄。")
                .foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            Text("系統設定 › 一般 › 登入項目與延伸功能 › 檔案提供者")
                .font(.system(size: 12))
                .foregroundStyle(Palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
            Button("開啟系統設定") { NSWorkspace.shared.open(Self.settingsURL) }
                .buttonStyle(.synonymPrimary)
        }
    }
}
