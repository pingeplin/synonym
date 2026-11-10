import SwiftUI

struct SignInView: View {
    @ObservedObject var controller: HostController
    @State private var useQuickConnect = true
    @State private var target = ""
    @State private var account = ""
    @State private var password = ""
    @State private var otp = ""
    @State private var trustDevice = true
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if controller.needsOtp {
                TextField("驗證碼", text: $otp)
                Toggle("信任這台裝置", isOn: $trustDevice)
                Button("確認") { run { await controller.submitOtp(otp, trustDevice: trustDevice) } }
            } else {
                Picker("連線方式", selection: $useQuickConnect) {
                    Text("QuickConnect ID").tag(true)
                    Text("位址").tag(false)
                }
                .pickerStyle(.segmented)
                field(useQuickConnect ? "QuickConnect ID" : "host 或 host:port", text: $target, error: .target)
                field("帳號", text: $account, error: .account)
                SecureField("密碼", text: $password)
                error(.password)
                Button("登入") {
                    let form = SignInForm(
                        target: useQuickConnect ? .quickConnect(target) : .address(target),
                        account: account,
                        password: password
                    )
                    run { await controller.signIn(form) }
                }
                .disabled(busy)
            }
            if let message = controller.signInError {
                Text(message).foregroundStyle(.red)
            }
        }
        .onDisappear { password = "" }
    }

    private func field(_ title: String, text: Binding<String>, error field: SignInField) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            TextField(title, text: text)
            error(field)
        }
    }

    @ViewBuilder
    private func error(_ field: SignInField) -> some View {
        if let message = controller.fieldErrors[field] {
            Text(message).font(.caption).foregroundStyle(.red)
        }
    }

    private func run(_ action: @escaping @MainActor () async -> Void) {
        busy = true
        Task {
            await action()
            busy = false
        }
    }
}
