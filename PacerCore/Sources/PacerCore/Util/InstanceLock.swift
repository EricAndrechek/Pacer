import Darwin
import Foundation

/// The single-instance gate: the user's own Pacer holds an exclusive `flock`
/// on `instance.lock` in the App Group container for as long as its process
/// lives, and a second normal launch that cannot take it exits.
///
/// **Why a lock, not a look at what is running.** The gate used to ask Launch
/// Services for every running process of the bundle and exit if it found one.
/// A diagnostic run (`make render-live`, the probes: `LaunchMode`) is a
/// process of the same bundle, so while one ran, every real launch found it
/// and exited: the crash relauncher's `open -n -g`, Sparkle's relaunch and
/// `make install`'s reopen all left Pacer down until the diagnostic ended
/// (2026-12-04: a four-minute render on a loaded Mac). Nothing Launch Services
/// reports tells the two apart (it changes a diagnostic's activation policy
/// when it routes an open to it), and on macOS 27 another process's
/// environment is not readable either. The diagnostic runs that work beside
/// the user's Pacer (the renders, the probes) never take this lock, so they
/// neither block a real launch nor are blocked by one. The runs that need it
/// closed (the archive modes, account assignment) do take it, recording no
/// pid: a real launch while one runs exits as if Pacer were running, rather
/// than opening the store or the archive beside it (`DiagnosticInstanceGate`).
///
/// **Why `flock`.** The kernel releases it when the process ends, however it
/// ends: a crash or a SIGKILL never leaves a lock behind, so there is nothing
/// to detect as stale. (A child it was launching at that very moment holds a
/// copy for a fraction of a millisecond more; see `release`. No relaunch is
/// that quick.) The file and the pid written in it stay; neither means
/// anything without the lock. The descriptor is close-on-exec: a child that
/// kept it (the crash relauncher outlives Pacer by design) would hold the lock
/// for a Pacer that has gone, and the one it relaunches would exit.
///
/// The holder writes its pid into the file, which is how a losing launch
/// knows which process to bring forward and how a diagnostic run finds the
/// user's Pacer to hand an open on to (`LaunchHandoff`). Only ever read as a
/// hint: the lock decides who holds it, the pid only names them.
public final class InstanceLock {

    public static let fileName = "instance.lock"

    /// `instance.lock` beside the store, in the App Group container.
    public static func defaultURL() throws -> URL {
        try PacerStore.sharedContainerURL().appendingPathComponent(fileName)
    }

    public enum Attempt {
        /// This process holds the lock until it ends.
        case acquired(InstanceLock)
        /// Another process holds it; `holder` is the pid it recorded, if any.
        case heldElsewhere(holder: Int32?)
        /// The lock could not be tried at all (the file could not be opened,
        /// or the filesystem has no `flock`). The caller decides; the app
        /// launches ungated rather than not at all.
        case unavailable(errno: Int32)
    }

    public let url: URL
    /// Internal for the tests' close-on-exec check.
    private(set) var descriptor: Int32

    private init(url: URL, descriptor: Int32) {
        self.url = url
        self.descriptor = descriptor
    }

    deinit { release() }

    /// Take the lock without waiting, and record `pid` in the file if it was
    /// free. Keep the returned lock for as long as the process should hold it.
    /// A nil `pid` leaves the file naming nobody: a diagnostic run holding the
    /// lock is not a Pacer to bring forward or hand an open to.
    public static func acquire(at url: URL, pid: Int32? = getpid()) -> Attempt {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                 withIntermediateDirectories: true)
        let fd = open(url.path, O_RDWR | O_CREAT | O_CLOEXEC, 0o644)
        guard fd >= 0 else { return .unavailable(errno: errno) }
        var result: Int32
        repeat { result = flock(fd, LOCK_EX | LOCK_NB) } while result != 0 && errno == EINTR
        guard result == 0 else {
            let error = errno
            close(fd)
            return error == EWOULDBLOCK ? .heldElsewhere(holder: recordedHolder(at: url)) : .unavailable(errno: error)
        }
        // Replace whatever an earlier holder left (it ended, or we would not
        // hold the lock). A failed write leaves the lock held and the pid
        // unknown, which a losing launch treats as "someone, not named".
        _ = ftruncate(fd, 0)
        if let pid {
            let line = Array("\(pid)\n".utf8)
            _ = line.withUnsafeBytes { pwrite(fd, $0.baseAddress, $0.count, 0) }
        }
        return .acquired(InstanceLock(url: url, descriptor: fd))
    }

    /// The pid the last holder recorded, read without touching the lock.
    /// May name a process that has ended: check it is running before using it.
    public static func recordedHolder(at url: URL) -> Int32? {
        let fd = open(url.path, O_RDONLY | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        var buffer = [UInt8](repeating: 0, count: 32)
        let count = buffer.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
        guard count > 0 else { return nil }
        let text = String(decoding: buffer.prefix(count), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let pid = Int32(text), pid > 0 else { return nil }
        return pid
    }

    /// Give the lock up. The app never does (the kernel does it at exit); a
    /// diagnostic run does, before it starts the user's Pacer, and tests do.
    ///
    /// Unlocked, not only closed (#669). An `flock` belongs to the open file,
    /// and it goes with the last descriptor for that file, in any process. A
    /// child being launched on another thread has one: the kernel copies the
    /// parent's descriptors into it, and close-on-exec closes them only once
    /// the new program is in place, `posix_spawn` included. Closing alone left
    /// the lock held until then, so a launch that came next found it taken.
    public func release() {
        guard descriptor >= 0 else { return }
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
        descriptor = -1
    }
}

/// The single-instance gate's decision, from an attempt at the lock.
public enum InstanceGate {

    public enum Decision: Equatable, Sendable {
        /// This is the user's Pacer.
        case run
        /// The lock could not be tried; launch anyway rather than not at all.
        case runUngated(errno: Int32)
        /// Another real Pacer holds the lock: exit, after bringing it forward
        /// if there is one to name and someone opened this launch. Not for the
        /// crash relauncher's launch (`relaunched`), which lost a race with a
        /// user reopening Pacer: nobody asked for anything to come forward.
        case exit(bringForward: Int32?)
    }

    public static func decide(_ attempt: InstanceLock.Attempt, relaunched: Bool) -> Decision {
        switch attempt {
        case .acquired: .run
        case .unavailable(let code): .runUngated(errno: code)
        case .heldElsewhere(let holder): .exit(bringForward: relaunched ? nil : holder)
        }
    }
}

/// A diagnostic run's side of the gate (`LaunchMode`).
///
/// A run that works beside the user's Pacer (the renders, the screenshot run,
/// the probes: a read-only or in-memory store) never touches the lock. A run
/// that needs Pacer closed (`LaunchMode.runsBesideTheApp` false: account
/// assignment writes the store, the archive modes hold the archive's lock)
/// takes it for the run, so any real launch meanwhile, including an `open -n`
/// (the render's exit trap, the crash relauncher, `make install`), exits at
/// the gate as if a normal Pacer held it, instead of starting a second
/// writer. It records no pid, and gives the lock up before it starts the
/// Pacer an open asked for during the run (`LaunchHandoff`), or that one
/// would exit too.
public enum DiagnosticInstanceGate {

    public enum Decision: Equatable, Sendable {
        /// Works beside the user's Pacer: the lock is not touched.
        case runLockFree
        /// Needs Pacer closed, and holds the lock for the run.
        case runHoldingLock
        /// Needs Pacer closed, but the lock could not be tried: run anyway,
        /// as a real launch does when its lock fails.
        case runUngated(errno: Int32)
        /// Needs Pacer closed, and the user's Pacer (or another such run)
        /// holds the lock: do not run.
        case refuse(holder: Int32?)
    }

    /// The run takes the lock: one of its modes needs Pacer closed.
    public static func takesLock(_ modes: Set<LaunchMode>) -> Bool {
        !LaunchMode.runBesideTheApp(modes)
    }

    /// Decide for `modes`, taking the lock at `url` if they need Pacer
    /// closed. Keep the returned lock for the run; release it before starting
    /// Pacer.
    public static func enter(_ modes: Set<LaunchMode>, at url: URL) -> (lock: InstanceLock?, decision: Decision) {
        guard takesLock(modes) else { return (nil, .runLockFree) }
        switch InstanceLock.acquire(at: url, pid: nil) {
        case .acquired(let lock): return (lock, .runHoldingLock)
        case .heldElsewhere(let holder): return (nil, .refuse(holder: holder))
        case .unavailable(let code): return (nil, .runUngated(errno: code))
        }
    }
}
