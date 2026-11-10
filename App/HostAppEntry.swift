import Foundation
import Shared

@main
enum HostAppEntry {
    /// With a `--` argument: run that command-line action and exit, without UI or start-up steps.
    /// Otherwise: the menu-bar app.
    static func main() {
        guard let command = HostCommand(arguments: Array(CommandLine.arguments.dropFirst())) else {
            SynonymApp.main()
            return
        }
        Task { @MainActor in
            if let files = GroupFiles.shared() {
                let runner = HostCommandRunner(deps: dependencies(for: command, files: files), files: files) {
                    await TerminationSignal.wait()
                }
                await runner.run(command)
            } else {
                FileHandle.standardError.write(Data("no App Group container \(Identifiers.appGroup)\n".utf8))
            }
            exit(EXIT_SUCCESS)
        }
        dispatchMain()
    }

    private static func dependencies(for command: HostCommand, files: GroupFiles) -> HostDependencies {
        #if DEBUG
        if command == .serve {
            return .system(relayLog: ServeLog(base: OSHostLogger(category: "relay"), file: files.serveLog))
        }
        #endif
        return .system()
    }
}

enum TerminationSignal {
    /// Returns when the process receives SIGTERM, which then no longer ends the process.
    static func wait() async {
        signal(SIGTERM, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            source.setEventHandler {
                guard !source.isCancelled else { return }
                source.cancel()
                continuation.resume()
            }
            source.resume()
        }
    }
}
