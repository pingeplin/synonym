import Combine
import Foundation

struct UpdateRelease: Equatable {
    let version: String
    /// The release page, from the appcast item's `<link>`.
    let page: URL?
}

enum UpdateChoice: Equatable {
    case install
    case dismiss
}

enum UpdateState: Equatable {
    /// The Debug build has no updater, so it never turns into the release app.
    case unavailable
    case idle
    case checking
    case upToDate
    case available(UpdateRelease)
    /// `fraction` is nil until the expected length is known, and while it is unknown or zero.
    case downloading(UpdateRelease, fraction: Double?)
    case extracting(UpdateRelease, fraction: Double?)
    case readyToInstall(UpdateRelease)
    case installing(UpdateRelease)
    case installed(version: String)
    case failed(String)
}

@MainActor
protocol UpdateEngine: AnyObject {
    func checkForUpdates()
}

/// What the About page shows of an update. The user driver of the engine reports each step here,
/// and the user's choices go back to the engine through the replies it handed over.
@MainActor
final class UpdateModel: ObservableObject {
    let currentVersion: String
    @Published private(set) var state: UpdateState
    /// The extension is moving files. Relaunching now would cut the transfers that go through the
    /// app's relay, so the install waits.
    @Published private(set) var isTransferring = false

    private let engine: (any UpdateEngine)?
    private var release: UpdateRelease?
    private var reply: ((UpdateChoice) -> Void)?
    private var cancellation: (() -> Void)?
    private var expectedBytes: UInt64?
    private var receivedBytes: UInt64 = 0
    private var transfers: AnyCancellable?

    init(engine: (any UpdateEngine)?, currentVersion: String, transferring: some Publisher<Bool, Never> = Just(false)) {
        self.engine = engine
        self.currentVersion = currentVersion
        state = engine == nil ? .unavailable : .idle
        // The controller publishes on the main thread.
        transfers = transferring.removeDuplicates().sink { [weak self] transferring in
            MainActor.assumeIsolated { self?.isTransferring = transferring }
        }
    }

    /// An update is ready, but the install has to wait for the transfers to end.
    var isWaitingForTransfers: Bool {
        guard case .readyToInstall = state else { return false }
        return isTransferring
    }

    var canCheck: Bool {
        switch state {
        case .idle, .upToDate, .installed, .failed: true
        default: false
        }
    }

    // MARK: User actions

    func check() {
        guard canCheck, let engine else { return }
        state = .checking
        engine.checkForUpdates()
    }

    func download() {
        guard case .available = state else { return }
        answer(.install)
    }

    func installAndRelaunch() {
        guard case .readyToInstall = state, !isTransferring else { return }
        answer(.install)
    }

    func cancel() {
        switch state {
        case .checking, .downloading:
            let cancel = cancellation
            cancellation = nil
            cancel?()
        case .available, .readyToInstall:
            answer(.dismiss)
        default:
            break
        }
    }

    // MARK: Engine events

    func checkStarted(cancel: @escaping () -> Void) {
        cancellation = cancel
        state = .checking
    }

    /// `downloaded`: an earlier session already downloaded this release, so it only needs installing.
    func found(_ release: UpdateRelease, downloaded: Bool, reply: @escaping (UpdateChoice) -> Void) {
        self.release = release
        self.reply = reply
        cancellation = nil
        state = downloaded ? .readyToInstall(release) : .available(release)
    }

    func notFound() {
        clearSession()
        state = .upToDate
    }

    func failed(_ message: String) {
        clearSession()
        state = .failed(message)
    }

    func downloadStarted(cancel: @escaping () -> Void) {
        guard let release else { return }
        cancellation = cancel
        expectedBytes = nil
        receivedBytes = 0
        state = .downloading(release, fraction: nil)
    }

    func expectedLength(_ bytes: UInt64) {
        expectedBytes = bytes
        showDownloadProgress()
    }

    func received(_ bytes: UInt64) {
        receivedBytes += bytes
        showDownloadProgress()
    }

    func extractionStarted() {
        guard let release else { return }
        cancellation = nil
        state = .extracting(release, fraction: nil)
    }

    func extracted(_ fraction: Double) {
        guard let release else { return }
        state = .extracting(release, fraction: min(max(fraction, 0), 1))
    }

    func readyToInstall(reply: @escaping (UpdateChoice) -> Void) {
        guard let release else { return }
        self.reply = reply
        state = .readyToInstall(release)
    }

    func installing() {
        guard let release else { return }
        state = .installing(release)
    }

    /// The relaunched app reports the update that replaced the previous version.
    func installed() {
        clearSession()
        state = .installed(version: currentVersion)
    }

    /// The engine ended the session. A result the user has to see stays; a step in progress goes.
    func dismissed() {
        clearSession()
        switch state {
        case .unavailable, .idle, .upToDate, .installed, .failed: break
        default: state = .idle
        }
    }

    // MARK: Private

    private func answer(_ choice: UpdateChoice) {
        let reply = reply
        self.reply = nil
        reply?(choice)
    }

    private func showDownloadProgress() {
        guard let release, case .downloading = state else { return }
        state = .downloading(release, fraction: fraction)
    }

    private var fraction: Double? {
        guard let expectedBytes, expectedBytes > 0 else { return nil }
        return min(Double(receivedBytes) / Double(expectedBytes), 1)
    }

    private func clearSession() {
        release = nil
        reply = nil
        cancellation = nil
        expectedBytes = nil
        receivedBytes = 0
    }
}
