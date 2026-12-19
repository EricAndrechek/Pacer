import PacerTestSandbox
import Darwin
import Foundation
import Testing
@testable import PacerCore

// The single-instance gate (`InstanceLock` + `InstanceGate`). It used to exit
// whenever any process of the bundle ran, a diagnostic run included, which
// kept the crash relauncher's, Sparkle's and `make install`'s launches down
// for as long as a render lasted (2026-12-04). These pin the cases: a
// diagnostic peer lets a launch through, a real peer stops it, and a lock left
// by a holder that ended (cleanly or killed) is no lock at all. A diagnostic
// that needs Pacer closed (archive, account assignment) holds the lock, so a
// real launch during it exits rather than becoming a second writer.

@Suite("Instance lock")
struct InstanceLockTests {

    private static func scratchLock() -> URL {
        TestSandbox.root
            .appendingPathComponent("pacer-instance-lock-\(UUID().uuidString)", isDirectory: true)
            .appendingPathComponent(InstanceLock.fileName)
    }

    private static func cleanUp(_ url: URL) {
        try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
    }

    private static func held(_ attempt: InstanceLock.Attempt) -> InstanceLock? {
        if case .acquired(let lock) = attempt { return lock }
        return nil
    }

    @Test("the first launch takes the lock and records its pid")
    func firstLaunch() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        let attempt = InstanceLock.acquire(at: url, pid: 4242)
        let lock = try #require(Self.held(attempt))
        #expect(InstanceGate.decide(attempt) == .run)
        #expect(InstanceLock.recordedHolder(at: url) == 4242)
        lock.release()
    }

    @Test("a real peer holding the lock: the launch exits and brings that peer forward")
    func realPeer() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        // flock locks belong to the open file description, so a second open in
        // this process conflicts exactly as a second process would.
        let peer = try #require(Self.held(InstanceLock.acquire(at: url, pid: 4242)))
        let attempt = InstanceLock.acquire(at: url, pid: 5151)
        #expect(Self.held(attempt) == nil)
        #expect(InstanceGate.decide(attempt) == .exit(bringForward: 4242))
        // The losing launch did not overwrite the holder's pid.
        #expect(InstanceLock.recordedHolder(at: url) == 4242)
        peer.release()
    }

    @Test("a diagnostic peer never takes the lock: the launch runs beside it")
    func diagnosticPeer() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        // What a diagnostic does with the file at most: the hand-off reads the
        // recorded pid, and nothing it does holds the lock.
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        let reader = open(url.path, O_RDWR | O_CREAT | O_CLOEXEC, 0o644)
        #expect(reader >= 0)
        defer { close(reader) }
        _ = InstanceLock.recordedHolder(at: url)
        let attempt = InstanceLock.acquire(at: url, pid: 4242)
        let lock = try #require(Self.held(attempt))
        #expect(InstanceGate.decide(attempt) == .run)
        lock.release()
    }

    @Test("a lock left by a holder that ended is free, and its stale pid is replaced")
    func staleFile() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        let first = try #require(Self.held(InstanceLock.acquire(at: url, pid: 4242)))
        first.release()
        // The file stays, naming a process that is gone.
        #expect(InstanceLock.recordedHolder(at: url) == 4242)
        let attempt = InstanceLock.acquire(at: url, pid: 5151)
        let second = try #require(Self.held(attempt))
        #expect(InstanceGate.decide(attempt) == .run)
        #expect(InstanceLock.recordedHolder(at: url) == 5151)
        second.release()
    }

    @Test("a longer stale pid is fully replaced, not overwritten in place")
    func shorterPidReplacesLonger() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        try Data("9999999\n".utf8).write(to: url)
        let lock = try #require(Self.held(InstanceLock.acquire(at: url, pid: 42)))
        #expect(InstanceLock.recordedHolder(at: url) == 42)
        lock.release()
    }

    @Test("a holder killed with SIGKILL leaves no lock behind")
    func crashedHolder() async throws {
        let lockf = "/usr/bin/lockf"
        guard FileManager.default.isExecutableFile(atPath: lockf) else { return }
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        // `lockf` takes an flock-style lock (O_EXLOCK) on the file and holds it
        // while its command runs; `cat` runs until its stdin closes, so the
        // test ends it by closing the pipe, not by leaving a stray process.
        let process = Process()
        process.executableURL = URL(fileURLWithPath: lockf)
        process.arguments = ["-k", url.path, "/bin/cat"]
        let input = Pipe(), output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        try process.run()
        defer { try? input.fileHandleForWriting.close() }

        // Until `lockf` has the lock (each try that wins gives it straight back).
        var attempt = InstanceLock.acquire(at: url)
        var tries = 0
        while let mine = Self.held(attempt), tries < 250 {
            mine.release()
            tries += 1
            try await Task.sleep(for: .milliseconds(20))
            attempt = InstanceLock.acquire(at: url)
        }
        // Held by another process. `lockf` records no pid, so the file still
        // names whoever wrote last: a hint the app checks before using.
        guard case .exit = InstanceGate.decide(attempt) else {
            Issue.record("expected the launch to exit while another process holds the lock")
            return
        }
        // `lockf` locks and then forks `cat`, and until `cat` is in place that
        // child has a copy of the lock too (#669). An echo says it is.
        try input.fileHandleForWriting.write(contentsOf: Data("x".utf8))
        _ = try output.fileHandleForReading.read(upToCount: 1)

        kill(process.processIdentifier, SIGKILL)
        process.waitUntilExit()
        attempt = InstanceLock.acquire(at: url)
        let lock = Self.held(attempt)
        #expect(lock != nil, "the kernel releases a killed holder's lock")
        #expect(InstanceGate.decide(attempt) == .run)
        lock?.release()
    }

    @Test("the lock's descriptor is close-on-exec, so no child keeps it")
    func closeOnExec() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        let lock = try #require(Self.held(InstanceLock.acquire(at: url)))
        #expect(fcntl(lock.descriptor, F_GETFD) & FD_CLOEXEC != 0)
        lock.release()
    }

    /// `close` alone does not give an `flock` up while any other descriptor for
    /// the same open file is left, and a child being launched on another
    /// thread holds one until its program is in place, close-on-exec or not.
    /// Other suites launch hundreds of children in this process, and one kept
    /// a released lock held on CI (#669). The copy stands in for that child.
    @Test("a released lock is free even while a child being launched still has a copy of it")
    func releaseWithAnInheritedCopy() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        let lock = try #require(Self.held(InstanceLock.acquire(at: url, pid: 4242)))
        let inherited = dup(lock.descriptor)
        try #require(inherited >= 0)
        defer { close(inherited) }
        // While it is held, the copy changes nothing.
        #expect(Self.held(InstanceLock.acquire(at: url, pid: 5151)) == nil)

        lock.release()
        let attempt = InstanceLock.acquire(at: url, pid: 5151)
        #expect(InstanceGate.decide(attempt) == .run)
        #expect(InstanceLock.recordedHolder(at: url) == 5151)
        Self.held(attempt)?.release()
    }

    @Test("a lock that cannot be opened launches ungated")
    func unavailable() {
        // A path under a regular file cannot be created.
        let file = TestSandbox.root
            .appendingPathComponent("pacer-instance-lock-file-\(UUID().uuidString)")
        FileManager.default.createFile(atPath: file.path, contents: Data())
        defer { try? FileManager.default.removeItem(at: file) }
        let attempt = InstanceLock.acquire(at: file.appendingPathComponent(InstanceLock.fileName))
        guard case .unavailable = attempt else {
            Issue.record("expected .unavailable, got \(attempt)")
            return
        }
        if case .runUngated = InstanceGate.decide(attempt) {} else {
            Issue.record("expected .runUngated")
        }
    }

    @Test("an empty or garbled file names no holder")
    func garbledHolder() throws {
        let url = Self.scratchLock()
        defer { Self.cleanUp(url) }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        #expect(InstanceLock.recordedHolder(at: url) == nil)
        try Data().write(to: url)
        #expect(InstanceLock.recordedHolder(at: url) == nil)
        try Data("pacer\n".utf8).write(to: url)
        #expect(InstanceLock.recordedHolder(at: url) == nil)
        try Data("-5\n".utf8).write(to: url)
        #expect(InstanceLock.recordedHolder(at: url) == nil)
    }
}
