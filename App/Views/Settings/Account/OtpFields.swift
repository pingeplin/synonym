import SwiftUI

/// The fields of the second sign-in step: the code from the authenticator app.
struct OtpFields: View {
    @Binding var code: String
    @Binding var trustDevice: Bool
    let submit: () -> Void

    var body: some View {
        Text("請輸入驗證器 App 顯示的驗證碼。")
            .foregroundStyle(Palette.secondaryText)
        AccountField(label: "驗證碼") {
            TextField("", text: $code)
                .monospacedDigit()
                .tracking(1.3)
                .textContentType(.oneTimeCode)
                .onSubmit(submit)
        }
        .frame(width: 160)
        Toggle("信任這台裝置", isOn: $trustDevice)
            .toggleStyle(.checkbox)
    }
}
