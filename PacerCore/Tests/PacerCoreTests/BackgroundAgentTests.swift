import Darwin
import Foundation
import PacerTestSandbox
import ServiceManagement
import Synchronization
import Testing
@testable import PacerCore

// Who keeps the engine running, with a macOS that is made up (no test may register anything
// with the Mac it runs on) and an engine that is a shell script. What only a real session
// shows is listed in docs/research/macos-background-agent.md.

@Suite("Background agent")
struct BackgroundAgentTests {

    // MARK: - The login agent

    /// `notFound` is what a fresh install reports.
    @Test(arguments: [SMAppService.Status.notRegistered, .notFound])
    func aFreshInstallIsRegisteredOnce(_ before: SMAppService.Status) async throws {
        let it = try Setup(before)
        let status = await it.agent.keepCounting(inBackground: true)
        #expect(status == .init(registration: .on, engine: .none, endsWithApp: false))
        await it.agent.keepCounting(inBackground: true)
        #expect(it.service.calls == ["register"])
        #expect(it.starts().isEmpty)
    }

    /// Only the person can turn it on again, and registering fails until then.
    @Test func whereItWasTurnedOffInLoginItemsTheAppRunsItItself() async throws {
        let it = try Setup(.requiresApproval)
        let status = await it.agent.keepCounting(inBackground: true)
        #expect(status.registration == .needsApproval)
        #expect(status.endsWithApp)
        #expect(it.service.calls.isEmpty)
        try await it.until { it.starts().count == 1 }

        // They turned it on: the next time the app looks, the child makes room.
        it.service.now = .enabled
        let after = await it.agent.keepCounting(inBackground: true)
        #expect(after == .init(registration: .on, engine: .none, endsWithApp: false))
        #expect(it.ends() == 1)
    }

    @Test func switchedOffItIsUnregisteredAndEndsWithTheApp() async throws {
        let it = try Setup(.enabled)
        let status = await it.agent.keepCounting(inBackground: false)
        #expect(status.registration == .off)
        #expect(status.endsWithApp)
        #expect(it.service.calls == ["unregister"])
        try await it.until { it.starts() == ["daemon --in-background --while-stdin-open --widget-file \(it.widgetFile)"] }

        // The app ends: the engine ends by itself, as its input has ended.
        await it.agent.endChild()
        #expect(it.ends() == 1)
        #expect(await it.agent.status().endsWithApp == false)
        // Nothing of it is left for the next call, and nothing to wait for.
        await it.agent.endChild()
    }

    @Test func anEngineThatHangsIsRegisteredAnew() async throws {
        let it = try Setup(.enabled)
        #expect(await it.agent.startAnew(inBackground: true).registration == .on)
        #expect(it.service.calls == ["unregister", "register"])

        let turnedOff = try Setup(.requiresApproval)
        #expect(await turnedOff.agent.startAnew(inBackground: true).endsWithApp)
        #expect(turnedOff.service.calls == [])
        try await turnedOff.until { turnedOff.starts().count == 1 }
        await turnedOff.agent.endChild()
    }

    /// macOS calls it enabled in both, and tells the app nothing (docs/research/macos-background-agent.md).
    @Test func anEngineThatMacOSLostIsStartedAnewWithoutBeingAsked() async throws {
        // As after the app was moved: launchd looks where it was, and only a new registration helps.
        let moved = try Setup(.enabled)
        #expect(await moved.agent.recover(inBackground: true).registration == .on)
        #expect(moved.service.calls == ["unregister", "register"])

        // Turned off in Login Items while the app is open: it goes on as the app's own.
        let turnedOff = try Setup(.requiresApproval)
        #expect(await turnedOff.agent.recover(inBackground: true).endsWithApp)
        #expect(turnedOff.service.calls == [])
        await turnedOff.agent.endChild()

        // One that is there and busy, or another's, is nobody's to end.
        let busy = try Setup(.enabled)
        let other = try Listener(at: busy.socket)
        defer { other.end() }
        await busy.agent.recover(inBackground: true)
        #expect(busy.service.calls == [])
    }

    /// As after an update: until the next login launchd goes on with the plist of the version before.
    @Test func anAgentThatWasRegisteredWithAnotherPlistIsRegisteredAnew() async throws {
        let it = try Setup(.enabled)
        // From before anybody wrote down with what.
        try it.write(plist: "one")
        #expect(await it.agent.keepCounting(inBackground: true).registration == .on)
        #expect(it.service.calls == ["unregister", "register"])
        await it.agent.keepCounting(inBackground: true)
        #expect(it.service.calls.count == 2)

        try it.write(plist: "another")
        await it.agent.keepCounting(inBackground: true)
        #expect(it.service.calls == ["unregister", "register", "unregister", "register"])
        #expect(it.starts().isEmpty)

        // The person turned it off, which a new registration would not change.
        it.service.now = .requiresApproval
        try it.write(plist: "a third")
        #expect(await it.agent.keepCounting(inBackground: true).endsWithApp)
        #expect(it.service.calls.count == 4)
        await it.agent.endChild()
    }

    @Test func turnedOnInLoginItemsWhileTheAppIsOpenTheChildMakesRoom() async throws {
        let it = try Setup(.requiresApproval, between: .milliseconds(50))
        await it.agent.keepCounting(inBackground: true)
        try await it.until { it.starts().count == 1 }
        try await Task.sleep(for: .milliseconds(400))
        #expect(it.ends() == 0)
        it.service.now = .enabled
        try await it.until { it.ends() == 1 }
        // It says so itself, a moment before it has ended.
        while await it.agent.status().endsWithApp { try await Task.sleep(for: .milliseconds(20)) }
        #expect(await it.agent.status() == .init(registration: .on, engine: .none, endsWithApp: false))
        #expect(it.starts().count == 1)
    }

    @Test func whenMacOSRefusesTheAppRunsItItself() async throws {
        let it = try Setup(.notFound)
        it.service.refuses = true
        let status = await it.agent.keepCounting(inBackground: true)
        #expect(status.registration == .off)
        #expect(status.endsWithApp)
        await it.agent.endChild()
    }

    /// As from a disk image. What macOS itself is on only reads too.
    @Test func anAppThatIsNotInstalledIsNotRegistered() throws {
        #expect(!BackgroundAgent.mayStay(URL(fileURLWithPath: "/bin/ls")))
        #expect(BackgroundAgent.mayStay(TestSandbox.root))
    }

    // MARK: - The child

    /// As after an update, which the engine ends for, and as after a crash.
    @Test func oneThatEndedIsStartedAgainAndNotAtOnce() async throws {
        let it = try Setup(.notFound, between: .milliseconds(300), script: "exit 0")
        let began = ContinuousClock.now
        await it.agent.keepCounting(inBackground: false)
        // Not `==`: it goes on, and a busy Mac can look away while the third and the fourth come.
        try await it.until { it.starts().count >= 3 }
        #expect(ContinuousClock.now - began >= .milliseconds(600))
        await it.agent.endChild()
        let count = it.starts().count
        try await Task.sleep(for: .milliseconds(700))
        #expect(it.starts().count == count)
    }

    @Test func oneThatDoesNotEndIsKilled() async throws {
        let it = try Setup(.notFound, patience: .milliseconds(200), script: "exec sleep 600")
        await it.agent.keepCounting(inBackground: false)
        try await it.until { it.starts().count == 1 }
        await it.agent.endChild()
        #expect(await it.agent.status().endsWithApp == false)
    }

    // MARK: - Another engine

    @Test func anotherEngineIsSeenAndNotDisturbed() async throws {
        let it = try Setup(.notFound, between: .milliseconds(200))
        let other = try Listener(at: it.socket)
        // The one that listens here is this very process.
        let path = try #require(Listener.ownPath)
        let status = await it.agent.keepCounting(inBackground: false)
        #expect(status == .init(registration: .off, engine: .another(path: path), endsWithApp: false))
        #expect(it.starts().isEmpty)

        // Its socket file is still there, as after a power cut, and nobody behind it.
        other.end()
        try await it.until { it.starts().count == 1 }
        #expect(await it.agent.status().engine == .none)
        await it.agent.endChild()
    }

    @Test func ourOwnEngineIsKnownThroughLinks() throws {
        let folder = try Setup.folder()
        let socket = folder.appendingPathComponent("s")
        #expect(BackgroundAgent.engine(at: socket.path, ours: "/nowhere") == .none)
        let listener = try Listener(at: socket)
        defer { listener.end() }
        let link = folder.appendingPathComponent("link").path
        try FileManager.default.createSymbolicLink(
            atPath: link, withDestinationPath: #require(Listener.ownPath))
        #expect(BackgroundAgent.engine(at: socket.path, ours: link) == .ours)
        // Longer than an address can be: an answer and not a crash.
        #expect(BackgroundAgent.engine(at: "/" + String(repeating: "a", count: 200), ours: link) == .none)
    }

    // MARK: - The files in the bundle

    @Test func theAgentFileNamesWhatIsInTheBundle() throws {
        let root = Self.repository
        let name = BackgroundAgent.plistName
        let file = try Data(contentsOf: root.appendingPathComponent("Engine/\(name)"))
        let plist = try #require(
            try PropertyListSerialization.propertyList(from: file, format: nil) as? [String: Any])
        #expect(plist["Label"] as? String == BackgroundAgent.label)
        #expect(plist["BundleProgram"] as? String == BackgroundAgent.programPath)
        #expect(plist["ProgramArguments"] as? [String] == [
            "pacerd", "daemon", "--in-background", "--widget-file",
            "~/Library/Group Containers/\(AppGroup.identifier)/widgets.json",
        ])
        #expect(plist["KeepAlive"] as? Bool == true)
        #expect(plist["RunAtLoad"] as? Bool == true)

        let project = try String(contentsOf: root.appendingPathComponent("project.yml"), encoding: .utf8)
        #expect(project.contains("path: Engine/\(name)"))
        #expect(project.contains("path: Vendor/pacerd/pacerd"))

        // The service of a `pacer` in no app, and those that bin/dev-install.sh takes away.
        let taken = ["com.ericandrechek.pacer.core", "com.ericandrechek.pacer.daemon",
                     "com.ericandrechek.pacer.daemon.dev"]
        #expect(!taken.contains(BackgroundAgent.label))
    }

    private static var repository: URL {
        (0..<4).reduce(URL(fileURLWithPath: #filePath)) { at, _ in at.deletingLastPathComponent() }
    }
}

/// An app with a made-up engine in it: it writes down that it was started and how, and that it
/// ended by itself.
private struct Setup {
    let agent: BackgroundAgent
    let service: MadeUpService
    let socket: URL
    var widgetFile: String { folder.appendingPathComponent("w.json").path }
    private let folder: URL
    private let notes = TestDefaults(prefix: "agent")

    init(
        _ status: SMAppService.Status,
        between: Duration = .seconds(60),
        patience: Duration = .seconds(30),
        script: String = "cat > /dev/null\necho >> \"$0.ends\""
    ) throws {
        folder = try Self.folder()
        let app = folder.appendingPathComponent("Acme.app")
        let program = app.appendingPathComponent(BackgroundAgent.programPath)
        try FileManager.default.createDirectory(
            at: program.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("#!/bin/sh\necho \"$*\" >> \"$0.starts\"\n\(script)\n".utf8).write(to: program)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: program.path)
        socket = folder.appendingPathComponent("s")
        service = MadeUpService(status)
        agent = BackgroundAgent(
            app: app, service: service, notes: notes.defaults, socket: socket,
            widgetFile: folder.appendingPathComponent("w.json"), between: between, patience: patience)
    }

    static func folder() throws -> URL {
        // Short: an address of a socket is at most 103 bytes.
        let folder = TestSandbox.root.appendingPathComponent(String(UUID().uuidString.prefix(8)))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    func write(plist: String) throws {
        let file = folder.appendingPathComponent("Acme.app/Contents/Library/LaunchAgents/\(BackgroundAgent.plistName)")
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(plist.utf8).write(to: file)
    }

    func starts() -> [String] { lines("starts") }
    func ends() -> Int { lines("ends").count }

    private func lines(_ of: String) -> [String] {
        let file = folder.appendingPathComponent("Acme.app/\(BackgroundAgent.programPath).\(of)")
        guard let text = try? String(contentsOf: file, encoding: .utf8) else { return [] }
        return text.split(separator: "\n", omittingEmptySubsequences: false).dropLast().map(String.init)
    }

    func until(_ isSo: () -> Bool) async throws {
        let limit = ContinuousClock.now + .seconds(30)
        while !isSo() {
            try #require(ContinuousClock.now < limit, "it did not happen in 30 seconds")
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}

private final class MadeUpService: LoginAgentService {
    private struct State { var now: SMAppService.Status, refuses = false, calls: [String] = [] }
    private let state: Mutex<State>

    init(_ now: SMAppService.Status) { state = Mutex(State(now: now)) }

    var now: SMAppService.Status {
        get { state.withLock(\.now) }
        set { state.withLock { $0.now = newValue } }
    }
    var refuses: Bool {
        get { state.withLock(\.refuses) }
        set { state.withLock { $0.refuses = newValue } }
    }
    var calls: [String] { state.withLock(\.calls) }

    func status() -> SMAppService.Status { now }

    func register() throws {
        try state.withLock {
            $0.calls.append("register")
            if $0.refuses { throw CocoaError(.featureUnsupported) }
            $0.now = .enabled
        }
    }

    func unregister() async throws {
        state.withLock {
            $0.calls.append("unregister")
            $0.now = .notRegistered
        }
    }
}

/// Somebody who answers at a socket.
private final class Listener: Sendable {
    private let line: Int32

    init(at url: URL) throws {
        line = socket(AF_UNIX, SOCK_STREAM, 0)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let name = Array(url.path.utf8)
        try #require(name.count < MemoryLayout.size(ofValue: address.sun_path))
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: name) }
        let size = socklen_t(MemoryLayout<sockaddr_un>.size)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(line, $0, size) }
        }
        try #require(bound == 0 && listen(line, 5) == 0)
    }

    func end() { close(line) }

    static var ownPath: String? {
        var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let length = proc_pidpath(getpid(), &buffer, UInt32(buffer.count))
        return length > 0 ? String(decoding: buffer.prefix(Int(length)), as: UTF8.self) : nil
    }
}
