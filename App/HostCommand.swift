enum HostCommand {
    case setup(nonce: String)
    case setupNoSecret
    case teardown

    init?(arguments: [String]) {
        switch (arguments.first, arguments.count) {
        case ("--setup", 2): self = .setup(nonce: arguments[1])
        case ("--setup-no-secret", 1): self = .setupNoSecret
        case ("--teardown", 1): self = .teardown
        default: return nil
        }
    }

    var action: String {
        switch self {
        case .setup: "setup"
        case .setupNoSecret: "setup-no-secret"
        case .teardown: "teardown"
        }
    }
}
