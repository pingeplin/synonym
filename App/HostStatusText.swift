import Foundation
import Shared

enum HostStatusText {
    /// What the menu shows above the actions.
    static func lines(state: HostState, route: ConnectionRoute?, menuIsOpen: Bool, trafficRate: TrafficRate?) -> [String] {
        var lines: [String]
        switch state {
        case .signedOut: lines = ["尚未登入"]
        case .needsSignIn: lines = ["請重新登入"]
        case .registering: lines = ["正在準備 Finder 裡的 Synonym…"]
        case .needsEnable: lines = ["需要啟用 Synonym"]
        case .running(let lastSync):
            lines = [lastSync.map { "已同步（\($0.formatted(date: .omitted, time: .shortened))）" } ?? "已連線"]
        case .offline: lines = ["離線"]
        case .needsRelayConsent: lines = ["需要你的同意"]
        case .needsCertificateTrust: lines = ["憑證需要確認"]
        case .signingOut: lines = ["正在登出…"]
        case .error(.unreachable): lines = ["無法連線"]
        case .error(.registerFailed): lines = ["無法在 Finder 裡加入 Synonym"]
        case .error(.removeFailed): lines = ["domain 移除失敗"]
        }
        guard state.polls else { return lines }
        if let route {
            lines.append(route.statusLine)
        }
        if menuIsOpen {
            lines.append(TrafficRateText.line(trafficRate))
        }
        return lines
    }

    static func signInError(_ error: Error) -> String {
        guard let core = error as? CoreError else {
            return "發生錯誤（\(reasonName(error))）"
        }
        switch core {
        case .NotAuthenticated: return "帳號或密碼不正確"
        case .OtpInvalid: return "驗證碼不正確"
        case .OtpRequired: return "需要驗證碼"
        case .ServerUnreachable: return "無法連線到 NAS"
        case .Api(let code, _): return "NAS 回傳錯誤 \(code)"
        default: return "登入失敗（\(variantName(core))）"
        }
    }
}

extension HostState {
    var isSignedIn: Bool {
        switch self {
        case .signedOut, .signingOut, .error(.removeFailed): false
        default: true
        }
    }
}
