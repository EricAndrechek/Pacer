import Foundation
import Testing

/// macOS ignores $TMPDIR in `FileManager.temporaryDirectory` and
/// `NSTemporaryDirectory()`, so a test that uses either writes to the shared
/// per-user temp dir and leaves it there when the run ends (thousands of
/// `pacer-*-<UUID>` dirs, stores and fixtures, 2026-12). Tests use
/// `TestSandbox`, whose root is removed at exit. The other places a test could
/// write outside it (Library folders, the App Group container) are refused too.
@Suite struct TestSandboxLintTests {
    @Test func noTestWritesOutsideTheSandbox() throws {
        // PacerCore/Tests: every test target, not just this one.
        let tests = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
        let walker = try #require(FileManager.default.enumerator(at: tests, includingPropertiesForKeys: nil))
        // Split so this file does not contain what it forbids.
        let forbidden = [
            "temporary" + "Directory", "NSTemporary" + "Directory",
            ".library" + "Directory", ".applicationSupport" + "Directory", ".caches" + "Directory",
            "container" + "URL(", "appendingPathComponent(\"Library",
            "\"/tmp/pace-",
        ]
        var offenders: [String] = []
        while let url = walker.nextObject() as? URL {
            guard url.pathExtension == "swift",
                  !["TestSandbox.swift", "TestSandboxLintTests.swift"].contains(url.lastPathComponent),
                  let text = try? String(contentsOf: url, encoding: .utf8) else { continue }
            for (i, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                // Comments may explain why; only code writes.
                if line.trimmingCharacters(in: .whitespaces).hasPrefix("//") { continue }
                if let hit = forbidden.first(where: { line.contains($0) }) {
                    offenders.append("\(url.lastPathComponent):\(i + 1) (\(hit))")
                }
            }
        }
        #expect(offenders.isEmpty, "use TestSandbox.root / TestSandbox.path: \(offenders)")
    }
}
