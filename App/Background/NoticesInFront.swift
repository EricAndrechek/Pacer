import PacerClient
import PacerCore
import PacerFeed
import UserNotifications

/// What macOS asks and tells the app of Pacer's notices, which the engine posts.
///
/// They are shown also while Pacer is in front (owner, 2026-10-29): macOS asks the app that is in
/// front whether to, and leaves out the banner and the sound where nobody answers. And it can be the
/// app that hears of a press (`NoticePress`).
final class NoticesInFront: NSObject, UNUserNotificationCenterDelegate, Sendable {
    private let open: @MainActor @Sendable () -> Void

    init(open: @escaping @MainActor @Sendable () -> Void) { self.open = open }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let userInfo = response.notification.request.content.userInfo
        switch NoticePress(action: response.actionIdentifier, userInfo: userInfo) {
        case .open: await open()
        case .mute(let name, let until):
            do {
                try await CoreFeed.shared.client.set(name, to: .number(until))
            } catch {
                Log.write("Notices", "a limit was not muted: \(error)")
            }
        case nil: Log.write("Notices", "a notice does not say what its button sets")
        }
    }
}
