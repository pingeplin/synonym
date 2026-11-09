import FileProvider
import Shared

@main
enum HostAppEntry {
    static func main() async {
        let arguments = Array(CommandLine.arguments.dropFirst())
        guard let command = HostCommand(arguments: arguments) else {
            let action = arguments.first.map { String($0.drop(while: { $0 == "-" })) } ?? "none"
            writeResult("ERROR \(action) unrecognized arguments: \(arguments.joined(separator: " "))")
            exit(EXIT_FAILURE)
        }
        do {
            let detail = try await run(command)
            writeResult((["OK", command.action] + detail).joined(separator: " "))
        } catch {
            writeResult("ERROR \(command.action) \(error)")
            exit(EXIT_FAILURE)
        }
    }

    /// Performs the command and returns extra words for the result line.
    private static func run(_ command: HostCommand) async throws -> [String] {
        let secret = SharedSecret.spikeNonce
        switch command {
        case .setup(let nonce):
            try secret.write(nonce)
            try await registerDomain()
            return []
        case .setupNoSecret:
            try secret.delete()
            try await registerDomain()
            return []
        case .teardown:
            try GroupFile.domainPath.remove()
            if let root = try await SpikeDomain.userVisibleRoot() {
                try GroupFile.domainPath.write(root.path)
            }
            try await SpikeDomain.unregister()
            try secret.delete()
            guard try secret.read() == nil else {
                throw TeardownError.keychainItemPresent
            }
            return ["keychain=absent"]
        }
    }

    /// Registers the domain and reports its folder in `domain-path.txt`.
    private static func registerDomain() async throws {
        try await SpikeDomain.register()
        guard let root = try await SpikeDomain.userVisibleRoot() else {
            throw NSFileProviderError(.providerNotFound)
        }
        try GroupFile.domainPath.write(root.path)
    }

    private static func writeResult(_ line: String) {
        do {
            try GroupFile.result.write(line)
        } catch {
            FileHandle.standardError.write(Data("cannot write result \(line): \(error)\n".utf8))
        }
    }
}

enum TeardownError: Error, CustomStringConvertible {
    case keychainItemPresent

    var description: String {
        "keychain=present: the keychain item still exists after teardown"
    }
}
