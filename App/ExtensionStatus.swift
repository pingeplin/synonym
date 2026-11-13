/// What the 進階 tab says about the File Provider extension.
enum ExtensionStatus: Equatable {
    case running, needsEnable, preparing, failed, signedOut, paused

    init(_ state: HostState) {
        switch state {
        case .needsEnable: self = .needsEnable
        case .registering: self = .preparing
        case .error(.registerFailed): self = .failed
        case .signedOut, .signingOut, .error(.removeFailed): self = .signedOut
        case .paused: self = .paused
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
        case .paused: "已暫停"
        }
    }

    /// The folder of the domain is in Finder while the extension runs, and while the sync is
    /// paused: a disconnected domain stays in Finder.
    var canRevealFolder: Bool {
        self == .running || self == .paused
    }

    var tone: StatusTone {
        switch self {
        case .running: .ok
        case .needsEnable: .warning
        case .preparing: .busy
        case .failed: .error
        case .signedOut: .idle
        case .paused: .paused
        }
    }
}
