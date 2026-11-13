/// A button of the sign-in pane.
enum SignInAction: Equatable {
    case signOut, cancel, confirm, signIn

    /// The buttons from left to right. `busy`: a sign-in call is running.
    static func available(needsOtp: Bool, reauthenticate: Bool, busy: Bool) -> [SignInAction] {
        if busy {
            return [.cancel]
        }
        let step: [SignInAction] = needsOtp ? [.cancel, .confirm] : [.signIn]
        return (reauthenticate ? [.signOut] : []) + step
    }

    var title: String {
        switch self {
        case .signOut: "登出"
        case .cancel: "取消"
        case .confirm: "確認"
        case .signIn: "登入"
        }
    }

    var isPrimary: Bool {
        switch self {
        case .confirm, .signIn: true
        case .signOut, .cancel: false
        }
    }
}
