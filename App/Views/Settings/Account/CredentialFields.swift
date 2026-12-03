import SwiftUI

/// The fields of the first sign-in step: the NAS, the account and the password.
struct CredentialFields: View {
    @Binding var useQuickConnect: Bool
    @Binding var target: String
    @Binding var account: String
    @Binding var password: String
    let errors: [SignInField: String]
    let submit: () -> Void

    var body: some View {
        ConnectionMethodPicker(useQuickConnect: $useQuickConnect)
        AccountField(label: useQuickConnect ? "QuickConnect ID" : "位址", error: errors[.target]) {
            TextField("", text: $target, prompt: useQuickConnect ? nil : Text("host 或 host:port"))
                .textContentType(.URL)
                .onSubmit(submit)
        }
        AccountField(label: "帳號", error: errors[.account]) {
            TextField("", text: $account)
                .textContentType(.username)
                .onSubmit(submit)
        }
        AccountField(label: "密碼", error: errors[.password]) {
            SecureField("", text: $password)
                .textContentType(.password)
                .onSubmit(submit)
        }
    }
}
