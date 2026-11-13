/// The pause item of the 「⋯」 menu; nil when the state can neither pause nor resume.
enum SyncPauseAction: Equatable {
    case pause, resume

    init?(_ state: HostState) {
        if state == .paused {
            self = .resume
        } else if state.syncs {
            self = .pause
        } else {
            return nil
        }
    }

    var title: String {
        switch self {
        case .pause: "暫停同步"
        case .resume: "繼續同步"
        }
    }
}
