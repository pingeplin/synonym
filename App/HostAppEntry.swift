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
                await HostCommandRunner(deps: .system(), files: files).run(command)
            } else {
                FileHandle.standardError.write(Data("no App Group container \(Identifiers.appGroup)\n".utf8))
            }
            exit(EXIT_SUCCESS)
        }
        dispatchMain()
    }
}
