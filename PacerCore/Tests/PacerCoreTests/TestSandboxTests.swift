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

    /// A root is removed whole, whatever a test left locked inside it: a
    /// read-only directory (its entries can't be unlinked until it is opened
    /// up) and unreadable ones, one inside another (their entries can't even
    /// be listed). Each is opened up on the way down, before its entries are
    /// read; a symlink out of the tree is removed, never followed.
    @Test func aRootIsRemovedWholeWithLockedDirectoriesInside() throws {
        let fm = FileManager.default
        let root = TestSandbox.root.appendingPathComponent("tree-\(UUID().uuidString)", isDirectory: true)
        let outside = TestSandbox.root.appendingPathComponent("outside-\(UUID().uuidString)", isDirectory: true)
        defer { try? fm.removeItem(at: outside) }
        let a = root.appendingPathComponent("a", isDirectory: true)
        let readOnly = a.appendingPathComponent("read-only", isDirectory: true)
        let deeper = readOnly.appendingPathComponent("deeper", isDirectory: true)
        let unreadable = a.appendingPathComponent("unreadable", isDirectory: true)
        let inner = unreadable.appendingPathComponent("inner", isDirectory: true)
        try fm.createDirectory(at: deeper, withIntermediateDirectories: true)
        try fm.createDirectory(at: inner, withIntermediateDirectories: true)
        try fm.createDirectory(at: outside, withIntermediateDirectories: true)
        try Data("x".utf8).write(to: readOnly.appendingPathComponent("f"))
        try Data("x".utf8).write(to: deeper.appendingPathComponent("g"))
        try Data("x".utf8).write(to: unreadable.appendingPathComponent("h"))
        try Data("x".utf8).write(to: inner.appendingPathComponent("i"))
        try Data("keep".utf8).write(to: outside.appendingPathComponent("k"))
        try fm.createSymbolicLink(at: a.appendingPathComponent("link"), withDestinationURL: outside)
        #expect(chmod(deeper.path, 0o500) == 0)
        #expect(chmod(readOnly.path, 0o500) == 0)
        #expect(chmod(inner.path, 0o000) == 0)
        #expect(chmod(unreadable.path, 0o000) == 0)
        #expect(chmod(a.path, 0o500) == 0)

        TestSandbox.removeTree(root)

        let left = fm.fileExists(atPath: root.path)
        if left {  // so a failure doesn't leave the tree locked for the exit handler
            for dir in [a, readOnly, deeper, unreadable, inner] { chmod(dir.path, 0o700) }
            try? fm.removeItem(at: root)
        }
        #expect(!left, "the root survived its removal")
        #expect(fm.fileExists(atPath: outside.appendingPathComponent("k").path), "followed the symlink out")
    }

    /// The sweep at start removes a root only when its owner is known to be
    /// gone: its pid has exited, or the process now holding that pid started
    /// after the root was made (a reused pid). A live owner's root stays,
    /// however old: a test process can run for days. So does anything it
    /// can't vouch for: a symlink, a name with no pid.
    @Test func theSweepRemovesOnlyRootsWhoseOwnerIsGone() throws {
        let fm = FileManager.default
        let base = TestSandbox.root.appendingPathComponent("sweep-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: base, withIntermediateDirectories: true)
        defer { TestSandbox.removeTree(base) }
        func makeRoot(_ owner: String) throws -> URL {
            let url = base.appendingPathComponent("pacer-tests-\(owner)-\(UUID().uuidString.prefix(6))",
                                                  isDirectory: true)
            try fm.createDirectory(at: url, withIntermediateDirectories: false)
            try Data("x".utf8).write(to: url.appendingPathComponent("f"))
            return url
        }

        // An exited process's pid.
        let exited = Process()
        exited.executableURL = URL(fileURLWithPath: "/usr/bin/true")
        try exited.run()
        exited.waitUntilExit()
        // A live process, started before the roots below are made.
        let sleeper = Process()
        sleeper.executableURL = URL(fileURLWithPath: "/bin/sleep")
        sleeper.arguments = ["60"]
        try sleeper.run()
        defer { sleeper.terminate(); sleeper.waitUntilExit() }

        // This process's own, its entries untouched for two days: kept (an
        // age limit removed it). Made now, after this process started; set in
        // that order because an earlier modification date drags the creation
        // date back with it.
        let live = try makeRoot("\(getpid())")
        try fm.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -2 * 86_400)],
                             ofItemAtPath: live.path)
        try fm.setAttributes([.creationDate: Date()], ofItemAtPath: live.path)
        // A live process's, made after it started: kept.
        let sleepers = try makeRoot("\(sleeper.processIdentifier)")
        // Made an hour before the live process with its pid started: that
        // process is not the one that made it.
        let reused = try makeRoot("\(sleeper.processIdentifier)")
        let anHourAgo = Date(timeIntervalSinceNow: -3_600)
        try fm.setAttributes([.creationDate: anHourAgo, .modificationDate: anHourAgo], ofItemAtPath: reused.path)
        // An exited process's: removed.
        let dead = try makeRoot("\(exited.processIdentifier)")
        // A symlink under an exited process's name: not followed, not removed.
        let target = base.appendingPathComponent("target", isDirectory: true)
        try fm.createDirectory(at: target, withIntermediateDirectories: false)
        try Data("keep".utf8).write(to: target.appendingPathComponent("k"))
        let link = base.appendingPathComponent("pacer-tests-\(exited.processIdentifier)-link")
        try fm.createSymbolicLink(at: link, withDestinationURL: target)
        // No pid in the name: nothing to check, so kept.
        let unnamed = try makeRoot("abc")

        TestSandbox.sweep(base)

        #expect(fm.fileExists(atPath: live.path), "a live owner's root was swept for its age")
        #expect(fm.fileExists(atPath: sleepers.path), "a live owner's root was swept")
        #expect(!fm.fileExists(atPath: reused.path), "a root whose pid was reused was kept")
        #expect(!fm.fileExists(atPath: dead.path), "an exited owner's root was kept")
        #expect((try? fm.destinationOfSymbolicLink(atPath: link.path)) != nil, "a symlink was removed")
        #expect(fm.fileExists(atPath: target.appendingPathComponent("k").path))
        #expect(fm.fileExists(atPath: unnamed.path))
    }
}
