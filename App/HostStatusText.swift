import Foundation
import Shared

enum HostStatusText {
    /// What the menu shows above the actions.
    static func lines(state: HostState, route: ConnectionRoute?, menuIsOpen: Bool, trafficRate: TrafficRate?) -> [String] {
        var lines: [String]
        switch state {
        case .signedOut: lines = ["尚未登入"]
        case .needsSignIn: lines = ["請重新登入"]
        case .registering: lines = ["正在設定"]
        case .needsEnable: lines = ["需要啟用延伸功能"]
        case .running(let lastSync):
            lines = [lastSync.map { "已同步（\($0.formatted(date: .omitted, time: .shortened))）" } ?? "已連線"]
        case .offline: lines = ["離線"]
        case .needsRelayConsent: lines = ["需要你的同意"]
        case .needsCertificateTrust: lines = ["憑證需要確認"]
        case .signingOut: lines = ["正在登出"]
        case .error(.unreachable): lines = ["無法連線"]
        case .error(.registerFailed): lines = ["無法完成設定"]
        case .error(.removeFailed): lines = ["無法完成登出"]
        case .paused: lines = ["已暫停同步"]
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

    /// Why the menu shows this state, below the title. It never names the NAS
    /// ("Menu shows the current connection route").
    static func reason(for state: HostState) -> String? {
        switch state {
        case .error(.unreachable):
            "連不到 NAS。網路恢復後會自動重試。"
        case .offline:
            "沒有網路。連上網路後會自動同步。"
        case .error(.registerFailed(let retries, let waited)):
            effort(attempts: retries, waited: waited) + "沒有加入 Synonym。"
        case .error(.removeFailed(let recoveries, let waited)):
            effort(attempts: recoveries, waited: waited) + "沒有移除 Synonym。"
        default:
            nil
        }
    }

    private static func effort(attempts: Int, waited: Int) -> String {
        if attempts > 0 {
            "重試了 \(attempts) 次（\(waited) 秒），Finder 還是"
        } else if waited > 0 {
            "等了 \(waited) 秒，Finder 還是"
        } else {
            "Finder "
        }
    }

    static let relayConsent = "無法直接連到 NAS。可以透過 Synology 的 QuickConnect relay 連線。Synology 的伺服器會結束 TLS 連線，所以 Synology 可以看到傳輸的內容。"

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
