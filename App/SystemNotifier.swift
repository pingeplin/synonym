import Foundation
import UserNotifications

/// The notification centre of the system, as `SystemNotifier` uses it.
protocol NotificationDelivering: Sendable {
    func requestAuthorization() async -> Bool
    func deliver(identifier: String, title: String, body: String) async throws
    func removeDelivered(identifier: String) async
    /// `handler` receives the identifier of each notification the user clicks.
    func onOpen(_ handler: @escaping @MainActor (String) -> Void)
}

/// Posts and withdraws in the order of the calls: a withdrawal never overtakes a post that still
/// waits for the authorization (spec 2611.0007, "Notifier asks permission and keeps the order").
final class SystemNotifier: UserNotifying {
    private let center: NotificationDelivering
    private let steps: AsyncStream<NoticeStep>.Continuation

    init(center: NotificationDelivering, log: HostLogging) {
        let (stream, continuation) = AsyncStream<NoticeStep>.makeStream()
        self.center = center
        steps = continuation
        Task { @MainActor in
            var denialLogged = false
            for await step in stream {
                switch step {
                case .withdraw(let notice):
                    await center.removeDelivered(identifier: notice.identifier)
                case .post(let notice):
                    guard await center.requestAuthorization() else {
                        if !denialLogged {
                            log.info("notifications are not allowed")
                            denialLogged = true
                        }
                        continue
                    }
                    do {
                        try await center.deliver(identifier: notice.identifier, title: notice.title, body: notice.body)
                    } catch {
                        log.warn("cannot post the \(notice.rawValue) notification: \(reasonName(error))")
                    }
                }
            }
        }
    }

    func post(_ notice: AttentionNotice) {
        steps.yield(.post(notice))
    }

    func withdraw(_ notice: AttentionNotice) {
        steps.yield(.withdraw(notice))
    }

    /// `handler` receives the notice of each notification the user clicks.
    func onOpen(_ handler: @escaping @MainActor (AttentionNotice) -> Void) {
        center.onOpen { identifier in
            if let notice = AttentionNotice(identifier: identifier) {
                handler(notice)
            }
        }
    }
}

/// `UNUserNotificationCenter`. `current()` is read only inside the methods: it needs an app
/// bundle, which the unit tests do not have.
final class SystemNotificationCenter: NSObject, NotificationDelivering, UNUserNotificationCenterDelegate, @unchecked Sendable {
    private var opened: (@MainActor (String) -> Void)?

    func requestAuthorization() async -> Bool {
        (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert])) ?? false
    }

    func deliver(identifier: String, title: String, body: String) async throws {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        try await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil))
    }

    func removeDelivered(identifier: String) async {
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [identifier])
    }

    /// Call it before the app finishes launching (UNUserNotificationCenter.h: the delegate must
    /// be set by then), so that the click that launched the app arrives too.
    func onOpen(_ handler: @escaping @MainActor (String) -> Void) {
        opened = handler
        UNUserNotificationCenter.current().delegate = self
    }

    /// Without this method a centre that has a delegate shows nothing while the app is in front.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if response.actionIdentifier == UNNotificationDefaultActionIdentifier {
            let identifier = response.notification.request.identifier
            let opened = opened
            Task { @MainActor in opened?(identifier) }
        }
        completionHandler()
    }
}
