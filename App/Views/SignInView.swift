import SwiftUI

/// The two sign-in steps. One view holds both, so the form stays filled when a code is wrong.
struct SignInView: View {
    @ObservedObject var controller: HostController
    let reauthenticate: Bool
    @Binding var busy: Bool
    @State private var useQuickConnect = true
    @State private var target = ""
    @State private var account = ""
    @State private var password = ""
    @State private var otp = ""
    @State private var trustDevice = true

    var body: some View {
        AccountPaneColumn {
            Group {
                if controller.needsOtp {
                    OtpFields(code: $otp, trustDevice: $trustDevice, submit: submitOtp)
                } else {
                    if reauthenticate {
                        Text("請重新登入").foregroundStyle(Palette.warning)
                    }
                    CredentialFields(
                        useQuickConnect: $useQuickConnect,
                        target: $target,
                        account: $account,
                        password: $password,
                        errors: controller.fieldErrors,
                        submit: submitForm
                    )
                }
            }
            .disabled(busy)
            if let message = controller.signInError {
                AccountErrorMessage(message: message)
            }
            AccountPaneActions {
                ForEach(actions, id: \.self) { action in
                    if action.isPrimary {
                        Button(action.title) { perform(action) }.buttonStyle(.synonymPrimary)
                    } else {
                        Button(action.title) { perform(action) }.buttonStyle(.synonymSecondary)
                    }
                }
            }
        }
        .onDisappear { password = "" }
    }

    private var actions: [SignInAction] {
        SignInAction.available(needsOtp: controller.needsOtp, reauthenticate: reauthenticate, busy: busy)
    }

    private func perform(_ action: SignInAction) {
        switch action {
        case .signOut: Task { await controller.signOut() }
        case .cancel: cancel()
        case .confirm: submitOtp()
        case .signIn: submitForm()
        }
    }

    private func cancel() {
        otp = ""
        controller.cancelSignIn()
    }

    private func submitForm() {
        let form = SignInForm(
            target: useQuickConnect ? .quickConnect(target) : .address(target),
            account: account,
            password: password
        )
        run { await controller.signIn(form) }
    }

    private func submitOtp() {
        run { await controller.submitOtp(otp, trustDevice: trustDevice) }
    }

    private func run(_ action: @escaping @MainActor () async -> Void) {
        guard !busy else { return }
        busy = true
        Task {
            await action()
            busy = false
        }
    }
}
