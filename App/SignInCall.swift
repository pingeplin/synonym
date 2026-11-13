import Shared

/// One `signIn` call that the user can abandon. An abandoned call still runs to its end; then
/// its core is shut down, so a session that the NAS opened late is closed.
@MainActor
final class SignInCall {
    typealias Outcome = Result<SignInResult, Error>

    private let core: CoreFacade
    private var waiter: CheckedContinuation<Outcome?, Never>?
    private var isFinished = false
    private var isAbandoned = false

    init(core: CoreFacade) {
        self.core = core
    }

    /// The result of `signIn`, or nil as soon as the call is abandoned.
    func run(otp: String?) async -> Outcome? {
        await withCheckedContinuation { continuation in
            waiter = continuation
            Task { await self.finish(await self.outcome(otp: otp)) }
        }
    }

    func abandon() {
        guard !isAbandoned else { return }
        isAbandoned = true
        if isFinished {
            Task { await core.shutdown() }
        } else {
            give(nil)
        }
    }

    private func outcome(otp: String?) async -> Outcome {
        do {
            return .success(try await core.signIn(otp: otp))
        } catch {
            return .failure(error)
        }
    }

    private func finish(_ outcome: Outcome) async {
        isFinished = true
        if isAbandoned {
            await core.shutdown()
        } else {
            give(outcome)
        }
    }

    private func give(_ outcome: Outcome?) {
        waiter?.resume(returning: outcome)
        waiter = nil
    }
}
