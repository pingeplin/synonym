import AppKit
import Sparkle

/// Sparkle's updater with a user driver that reports to the About page instead of opening
/// Sparkle's own windows.
@MainActor
final class SparkleUpdates: UpdateEngine {
    private let driver = SparkleUserDriver()
    private lazy var updater = SPUUpdater(hostBundle: .main, applicationBundle: .main, userDriver: driver, delegate: nil)

    /// Starts the updater. When it cannot start, such as when the feed or the key is missing from
    /// Info.plist, the model shows why.
    func start(reportingTo model: UpdateModel) {
        driver.model = model
        do {
            try updater.start()
        } catch {
            model.failed(error.localizedDescription)
        }
    }

    func checkForUpdates() {
        updater.checkForUpdates()
    }
}

@MainActor
private final class SparkleUserDriver: NSObject, SPUUserDriver {
    weak var model: UpdateModel?

    func show(
        _ request: SPUUpdatePermissionRequest, reply: @escaping (SUUpdatePermissionResponse) -> Void
    ) {
        reply(SUUpdatePermissionResponse(automaticUpdateChecks: false, sendSystemProfile: false))
    }

    func showUserInitiatedUpdateCheck(cancellation: @escaping () -> Void) {
        model?.checkStarted(cancel: cancellation)
    }

    func showUpdateFound(
        with appcastItem: SUAppcastItem, state: SPUUserUpdateState, reply: @escaping (SPUUserUpdateChoice) -> Void
    ) {
        guard !appcastItem.isInformationOnlyUpdate else {
            reply(.dismiss)
            model?.failed("版本 \(appcastItem.displayVersionString) 需要從發佈頁下載。")
            return
        }
        let release = UpdateRelease(version: appcastItem.displayVersionString, page: appcastItem.infoURL)
        model?.found(release, downloaded: state.stage != .notDownloaded) { reply($0.sparkle) }
    }

    func showUpdateReleaseNotes(with downloadData: SPUDownloadData) {}

    func showUpdateReleaseNotesFailedToDownloadWithError(_ error: any Error) {}

    func showUpdateNotFoundWithError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        acknowledgement()
        model?.notFound()
    }

    func showUpdaterError(_ error: any Error, acknowledgement: @escaping () -> Void) {
        acknowledgement()
        model?.failed(error.localizedDescription)
    }

    func showDownloadInitiated(cancellation: @escaping () -> Void) {
        model?.downloadStarted(cancel: cancellation)
    }

    func showDownloadDidReceiveExpectedContentLength(_ expectedContentLength: UInt64) {
        model?.expectedLength(expectedContentLength)
    }

    func showDownloadDidReceiveData(ofLength length: UInt64) {
        model?.received(length)
    }

    func showDownloadDidStartExtractingUpdate() {
        model?.extractionStarted()
    }

    func showExtractionReceivedProgress(_ progress: Double) {
        model?.extracted(progress)
    }

    func showReady(toInstallAndRelaunch reply: @escaping (SPUUserUpdateChoice) -> Void) {
        model?.readyToInstall { reply($0.sparkle) }
    }

    func showInstallingUpdate(withApplicationTerminated applicationTerminated: Bool, retryTerminatingApplication: @escaping () -> Void) {
        model?.installing()
    }

    func showUpdateInstalledAndRelaunched(_ relaunched: Bool, acknowledgement: @escaping () -> Void) {
        acknowledgement()
        model?.installed()
    }

    func showUpdateInFocus() {
        NSApp.activate()
    }

    func dismissUpdateInstallation() {
        model?.dismissed()
    }
}

private extension UpdateChoice {
    var sparkle: SPUUserUpdateChoice {
        switch self {
        case .install: .install
        case .dismiss: .dismiss
        }
    }
}
