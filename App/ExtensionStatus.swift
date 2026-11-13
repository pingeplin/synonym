/// What the 進階 tab says about the File Provider extension.
enum ExtensionStatus: Equatable {
    case running, needsEnable, preparing, failed, signedOut

    init(_ state: HostState) {
        switch state {
        case .needsEnable: self = .needsEnable
        case .registering: self = .preparing
        case .error(.registerFailed): self = .failed
        case .signedOut, .signingOut, .error(.removeFailed): self = .signedOut
        case .running, .offline, .needsSignIn, .needsRelayConsent, .needsCertificateTrust, .error(.unreachable): self = .running
        }
    }

    var title: String {
        switch self {
        case .running: "執行中"
        case .needsEnable: "需要啟用"
        case .preparing: "正在設定"
        case .failed: "無法完成設定"
        case .signedOut: "未登入"
        }
    }

    /// The folder of the domain is in Finder only while the extension runs.
    var canRevealFolder: Bool {
        self == .running
    }

    var tone: StatusTone {
        switch self {
        case .running: .ok
        case .needsEnable: .warning
        case .preparing: .busy
        case .failed: .error
        case .signedOut: .idle
        }
    }
}
