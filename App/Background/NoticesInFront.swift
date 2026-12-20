import UserNotifications

/// Shows Pacer's notices also while Pacer is in front (owner, 2026-10-29).
///
/// The engine posts them, but macOS asks the app that is in front whether to show them, and leaves
/// out the banner and the sound where nobody answers. What is pressed on one goes to the engine.
final class NoticesInFront: NSObject, UNUserNotificationCenterDelegate, Sendable {
    /// macOS does not keep it.
    static let shared = NoticesInFront()

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }
}
