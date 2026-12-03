/// The system notification for a host state that needs the user (spec 2611.0007,
/// "Each notification kind has fixed text" to "Clicking a notification selects the settings tab").
enum AttentionNotice: String, CaseIterable {
    case relayConsent, certificate, signIn, enable, registerFailed

    init?(_ state: HostState) {
        switch state {
        case .needsRelayConsent: self = .relayConsent
        case .needsCertificateTrust: self = .certificate
        case .needsSignIn: self = .signIn
        case .needsEnable: self = .enable
        case .error(.registerFailed): self = .registerFailed
        case .signedOut, .registering, .running, .offline, .paused, .signingOut, .error(.removeFailed), .error(.unreachable): return nil
        }
    }

    private static let identifierPrefix = "attention."

    var identifier: String {
        Self.identifierPrefix + rawValue
    }

    init?(identifier: String) {
        guard identifier.hasPrefix(Self.identifierPrefix) else { return nil }
        self.init(rawValue: String(identifier.dropFirst(Self.identifierPrefix.count)))
    }

    var title: String {
        switch self {
        case .relayConsent: "需要你的同意"
        case .certificate: "憑證需要確認"
        case .signIn: "需要重新登入"
        case .enable: "需要啟用延伸功能"
        case .registerFailed: "無法完成設定"
        }
    }

    /// Never names the NAS ("Menu shows the current connection route").
    var body: String {
        switch self {
        case .relayConsent: "無法直接連到 NAS。請打開設定，然後選擇是否使用 Synology 中繼。"
        case .certificate: "無法確認 NAS 的憑證。請打開設定，然後檢查憑證。"
        case .signIn: "登入已過期。請打開設定，然後重新登入。"
        case .enable: "請按選單列的 Synonym 圖示，然後依照說明啟用。"
        case .registerFailed: "Finder 沒有加入 Synonym。請按選單列的 Synonym 圖示，然後重試。"
        }
    }

    /// The Settings tab that a click on the notification selects.
    var settingsTab: SettingsTab {
        switch self {
        case .relayConsent, .certificate, .signIn: .account
        case .enable, .registerFailed: .advanced
        }
    }
}

enum NoticeStep: Equatable {
    case post(AttentionNotice), withdraw(AttentionNotice)
}

extension AttentionNotice {
    /// What a state change does to the notifications: the notice of the state that was left is
    /// withdrawn, the notice of the state that was entered is posted. An open menu already shows
    /// the state, so nothing is posted then.
    static func steps(from old: HostState, to new: HostState, menuIsOpen: Bool) -> [NoticeStep] {
        let left = AttentionNotice(old)
        let entered = AttentionNotice(new)
        guard left != entered else { return [] }
        var steps: [NoticeStep] = []
        if let left {
            steps.append(.withdraw(left))
        }
        if let entered, !menuIsOpen {
            steps.append(.post(entered))
        }
        return steps
    }
}
