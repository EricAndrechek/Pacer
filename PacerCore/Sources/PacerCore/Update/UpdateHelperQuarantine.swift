import Darwin
import Foundation

/// Takes macOS's "downloaded from the internet" mark (`com.apple.quarantine`)
/// off Sparkle's own progress helper, `Updater.app`, inside Pacer.
///
/// **Why.** A Pacer dragged out of a downloaded DMG carries the mark on every
/// file. Opening it and confirming does not always cover the helper nested in
/// its Sparkle framework, which launchd starts during an update. Sparkle up to
/// 2.10 cleared the mark from the helper just before starting it
/// (`SUInstallerLauncher.m`, `submitProgressToolAtPath:`); 2.11.0 no longer
/// does (sparkle-project/Sparkle#2967, "we no longer copy the progress tool
/// outside the app bundle").
///
/// This is a precaution. launchd probably starts a marked helper: no Sparkle
/// clears the mark from `Autoupdate`, which it starts the same way. But that
/// was never shown on a Mac that enforces Gatekeeper, and if it is wrong, a new
/// user's first update fails, and so does every later one. So Pacer keeps doing
/// what Sparkle did: the same files, the same way. An update Sparkle installed
/// has no mark, and then this changes nothing.
///
/// The helper is Pacer's own code, signed and notarized with it; nothing
/// outside `Updater.app` is touched.
public enum UpdateHelperQuarantine {
    static let attribute = "com.apple.quarantine"

    public struct Result: Equatable, Sendable {
        /// Files and folders the mark was taken off.
        public var cleared = 0
        /// `errno` of the first one it could not be taken off: a read-only copy,
        /// or one an administrator installed for someone else. Sparkle could
        /// not do it there either.
        public var firstError: Int32?
    }

    /// Clears the mark from `root` and everything in it. Links are not
    /// followed, and one failure does not stop the rest.
    @discardableResult
    public static func clear(_ root: URL) -> Result {
        var result = Result()
        clearOne(root.path, into: &result)
        // The enumerator does not go into linked folders.
        let inside = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)
        while let next = inside?.nextObject() as? URL {
            clearOne(next.path, into: &result)
        }
        return result
    }

    private static func clearOne(_ path: String, into result: inout Result) {
        guard getxattr(path, attribute, nil, 0, 0, XATTR_NOFOLLOW) >= 0 else { return }
        if removexattr(path, attribute, XATTR_NOFOLLOW) == 0 {
            result.cleared += 1
        } else if result.firstError == nil {
            result.firstError = errno
        }
    }
}
