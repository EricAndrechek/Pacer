import Foundation
import Testing
@testable import PacerPace
import PacerTestSandbox

/// The per-session files beside `pacer`'s state, and their pruning.
@Suite("PaceStateFile: pruning per-session files")
struct PaceStateFileTests {

    /// 0.9.19's opt-in tool gate is gone (0.9.20), but a Mac that turned it
    /// on keeps its per-session files: they go after `sessionFileLifetime`
    /// untouched, like any session's, and only files of the names it wrote.
    @Test func theRemovedToolGatesLeftoversArePrunedAfterTheSessionLifetime() throws {
        let fm = FileManager.default
        let dir = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pace-prune-\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let now = Date()
        let lifetime = PaceStateFile.sessionFileLifetime
        func file(_ name: String, age: TimeInterval) throws -> URL {
            let url = dir.appendingPathComponent(name)
            try "{}\n".write(to: url, atomically: true, encoding: .utf8)
            try fm.setAttributes([.modificationDate: now.addingTimeInterval(-age)], ofItemAtPath: url.path)
            return url
        }
        let prefix = PaceStateFile.toolGatePrefix
        let gone = try [
            file("\(prefix)deadbeef.json", age: lifetime + 60),
            // Its refresh lock goes with it.
            file("\(prefix)deadbeef.json.lock", age: lifetime + 60),
            file("\(prefix)deadbeef.cache", age: lifetime + 60),
            // A cache's temporary copy, left by a hook stopped before its rename.
            file("\(prefix)deadbeef.cache.4242", age: lifetime + 60),
        ]
        let kept = try [
            // Inside the lifetime.
            file("\(prefix)cafe0001.json", age: lifetime - 60),
            file("\(prefix)cafe0001.cache", age: lifetime - 60),
            file("\(prefix)cafe0001.cache.4243", age: lifetime - 60),
            // Not a name the gate wrote.
            file("\(prefix)cafe0002.cache.bak", age: lifetime + 60),
            file("\(prefix)cafe0002.cache.42a", age: lifetime + 60),
            file("tool-gate-notes.txt", age: lifetime + 60),
        ]
        PaceStateFile.pruneSessionFiles(beside: dir.appendingPathComponent("state-session-0f3c9a12.json").path,
                                        now: now)
        for url in gone { #expect(!fm.fileExists(atPath: url.path), "\(url.lastPathComponent)") }
        for url in kept { #expect(fm.fileExists(atPath: url.path), "\(url.lastPathComponent)") }
    }

    @Test func aCacheTemporaryEndsInAPid() {
        let prefix = PaceStateFile.toolGatePrefix
        #expect(PaceStateFile.isCacheTemporary("\(prefix)deadbeef.cache.4242"))
        #expect(!PaceStateFile.isCacheTemporary("\(prefix)deadbeef.cache."))
        #expect(!PaceStateFile.isCacheTemporary("\(prefix)deadbeef.cache.42a"))
        #expect(!PaceStateFile.isCacheTemporary("\(prefix)deadbeef.cache"))
        #expect(!PaceStateFile.isCacheTemporary("\(prefix)deadbeef.json"))
    }
}
