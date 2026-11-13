/// What the 進階 tab says about the File Provider extension.
enum AdvancedExtensionStatus: Equatable {
    case running, needsEnable, preparing, signedOut

    init(_ state: HostState) {
        switch state {
        case .running, .offline, .error(.unreachable): self = .running
        case .needsEnable: self = .needsEnable
        case .registering: self = .preparing
        default: self = .signedOut
        }
    }

    var title: String {
        switch self {
        case .running: "執行中"
        case .needsEnable: "需要啟用"
        case .preparing: "正在準備"
        case .signedOut: "未登入"
        }
    }

    var tone: StatusTone {
        switch self {
        case .running: .ok
        case .needsEnable: .warning
        case .preparing: .busy
        case .signedOut: .idle
        }
    }
}
