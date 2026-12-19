import Foundation
import Security

/// What the app and its widgets share on this Mac: their preferences and a folder. The daemon's
/// store is not in it.
public enum AppGroup {
    /// What the published build is signed with, for a binary whose entitlement cannot be read,
    /// as in the tests. The `<TeamID>.` in front is what keeps macOS from asking
    /// (docs/research/tcc-app-management.md).
    private static let published = "YZXWMJ5VBY.com.ericandrechek.pacer"

    /// Read from the running binary's entitlement, so that a contributor who builds under their
    /// own Apple Developer account gets a matching one with no source edits
    /// (`bin/dev-install.sh`, CONTRIBUTING "Building and running it yourself").
    public static let identifier: String = {
        guard let task = SecTaskCreateFromSelf(nil),
              let groups = SecTaskCopyValueForEntitlement(
                task, "com.apple.security.application-groups" as CFString, nil) as? [String],
              let first = groups.first
        else { return published }
        return groups.first { $0.hasSuffix(".com.ericandrechek.pacer") } ?? first
    }()

    /// Nil where macOS gives none.
    public static var folder: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: identifier)
    }
}
