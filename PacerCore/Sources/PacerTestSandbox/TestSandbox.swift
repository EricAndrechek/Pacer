import Foundation
import PacerTestSandboxC

/// Where a test process may write. Linked into every test target; the C
/// constructor in `PacerTestSandboxC` has already made the directory when this
/// runs, and removes it when the process exits (or the next test process does,
/// after a crash).
///
/// Tests use this instead of `FileManager.default.temporaryDirectory` and
/// `NSTemporaryDirectory()`, which on macOS ignore `$TMPDIR` and so point at the
/// shared per-user temp dir, where every run left its files for good
/// (`TestSandboxLintTests` fails on a direct use).
public enum TestSandbox {
    /// The per-process root, `…/pacer-tests-<pid>-XXXXXX`.
    public static let root: URL = {
        guard let c = pacer_test_sandbox_root() else {
            fatalError("test sandbox root could not be created: refusing to write to the shared temp dir")
        }
        return URL(fileURLWithPath: String(cString: c), isDirectory: true)
    }()

    /// `NSTemporaryDirectory()`'s shape: a path with a trailing slash.
    public static let path: String = root.path + "/"

    /// What removes a root at exit, on `url`: everything under it, read-only
    /// and unreadable directories included, never through a symlink. For the
    /// sandbox's own tests.
    public static func removeTree(_ url: URL) {
        pacer_test_sandbox_remove_tree(url.path)
    }

    /// The sweep each test process runs over the shared temp dir at start, on
    /// `base`: every `pacer-tests-<pid>-…` directory whose creating process
    /// has exited goes. For the sandbox's own tests.
    public static func sweep(_ base: URL) {
        pacer_test_sandbox_sweep(base.path)
    }
}
