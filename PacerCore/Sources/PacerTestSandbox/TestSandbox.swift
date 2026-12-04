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
}
