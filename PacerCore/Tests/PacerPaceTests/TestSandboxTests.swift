import Foundation
import PacerTestSandbox
import Testing

/// The C constructor made a private root before any test ran, and $TMPDIR points
/// into it. If `PacerTestSandbox` were not linked in, `TestSandbox.root` would
/// trap here instead of tests quietly writing to the shared temp dir.
@Suite struct TestSandboxTests {
    @Test func theProcessHasAPrivateRoot() {
        let root = TestSandbox.root.path
        #expect(root.contains("/pacer-tests-\(getpid())-"), "root: \(root)")
        #expect(FileManager.default.fileExists(atPath: root))
        #expect(ProcessInfo.processInfo.environment["TMPDIR"] == root)
    }
}
