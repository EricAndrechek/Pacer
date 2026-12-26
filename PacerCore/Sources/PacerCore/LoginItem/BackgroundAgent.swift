import Darwin
import Foundation
import ServiceManagement

/// Who keeps the engine running: `Contents/MacOS/pacerd`, the Rust program that counts, stores,
/// asks for limits and answers (docs/mac-app-design.md).
///
/// macOS does, as a login agent, for as long as the person is logged in and whether or not the
/// app is open. Where that is off, in Settings or in System Settings → Login Items, the app runs
/// it as a child that ends with the app.
///
/// Two ways and one engine: it keeps one data folder, and a second one for that folder ends at
/// once with exit code 1. So whichever of the two is not wanted is ended first.
///
/// An actor, so that none of it is on the main thread: asking macOS for the status is a round
/// trip to another process, which has taken seconds (PACER-N).
public actor BackgroundAgent {
    /// Not `com.ericandrechek.pacer.core`: that is the service of a `pacer` that is in no app
    /// (`pacer setup`), which can be on the same Mac. Nor a name of the retired Swift daemon's.
    public static let label = "com.ericandrechek.pacer.engine"
    /// In `Contents/Library/LaunchAgents`.
    public static let plistName = label + ".plist"
    /// What the login agent was registered with.
    static let registeredPlist = "pacer.engine.registeredPlist"
    /// In the app.
    public static let programPath = "Contents/MacOS/pacerd"
    /// In the app: the small program agents start for a gate and a status, which starts the whole
    /// program (`pacerd`) for anything else.
    public static let gatePath = "Contents/MacOS/pacer-gate"

    /// What macOS says of the login agent.
    public enum Registration: String, Sendable {
        case off
        case on
        /// Turned off in Login Items, where only the person can turn it on again
        /// (`openLoginItems`). Registering fails until then.
        case needsApproval
    }

    /// Who keeps the data folder at this moment.
    public enum Engine: Equatable, Sendable {
        case none
        /// This app's, whoever started it.
        case ours
        /// Another Pacer engine is already running, as that of `pacer setup`. Ours is tried
        /// again every ten seconds and takes over once that one has ended. For a few seconds
        /// after an update it can be the old one of ours, which is about to end.
        case another(path: String?)
    }

    public struct Status: Equatable, Sendable {
        public var registration: Registration
        public var engine: Engine
        /// The app runs it and ends it, so nothing is counted while the app is closed.
        public var endsWithApp: Bool
    }

    private let service: any LoginAgentService
    private let program: URL
    private let plist: URL
    /// Whose, so that a later version of the app knows with what it was registered.
    nonisolated(unsafe) private let notes: UserDefaults
    private let socket: String
    /// What the widgets are drawn from. The login agent's plist names the same one.
    private let widgetFile: String?
    /// What the child has. The login agent has launchd's.
    private let environment: [String: String]
    /// As launchd does it: an engine that ends at once is not started more often than this.
    private let between: Duration
    /// What the child has to end by itself. Nothing is lost by killing it, only its last second.
    private let patience: Duration

    private var wantsChild = false
    private var child: Child?
    private var lastStart: ContinuousClock.Instant?
    /// What was in the child's place when it was last to be started.
    private var sawRunning = Engine.none
    private var retry: Task<Void, Never>?
    private var approval: Task<Void, Never>?
    private var waiting: [CheckedContinuation<Void, Never>] = []

    private struct Child {
        let process: Process
        /// The engine ends when this is closed, which the kernel does if the app crashes.
        let input: FileHandle
    }

    public init(
        app: URL = Bundle.main.bundleURL,
        service: any LoginAgentService = MacLoginAgentService(),
        notes: UserDefaults = PacerPreferences.privateStore,
        socket: URL = BackgroundAgent.usualSocket,
        widgetFile: URL? = WidgetFile.place,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        between: Duration = .seconds(10),
        patience: Duration = .seconds(3)
    ) {
        self.program = app.appendingPathComponent(Self.programPath)
        self.plist = app.appendingPathComponent("Contents/Library/LaunchAgents/" + Self.plistName)
        self.service = service
        self.notes = notes
        self.socket = socket.path
        self.widgetFile = widgetFile?.path
        self.environment = environment
        self.between = between
        self.patience = patience
    }

    /// Where the engine answers. Its folder is outside the App Group, as programs that Claude
    /// Code starts write there too.
    public static var usualSocket: URL {
        URL.applicationSupportDirectory.appendingPathComponent("pacer-core/pacer.sock")
    }

    public func status() -> Status {
        Status(
            registration: registration(),
            engine: Self.engine(at: socket, ours: program.path),
            endsWithApp: child != nil)
    }

    /// The switch "Keep counting in the background", and the same once each time the app opens.
    /// Either way an engine runs afterwards, unless another one does. One call at a time: the
    /// switch waits for the answer.
    @discardableResult
    public func keepCounting(inBackground: Bool) async -> Status {
        do {
            let plist = try? Data(contentsOf: plist)
            if inBackground, registration() == .on, Self.mayStay(program),
                let plist, plist != notes.data(forKey: Self.registeredPlist) {
                // Until the next login launchd goes on with the plist it was given. After an update it
                // would start this version's engine with the options of the one before.
                Log.write("BackgroundAgent", "registered with another plist; doing it anew")
                try await service.unregister()
            }
            if inBackground, registration() == .off, Self.mayStay(program) {
                // Or the agent would find the child in its place.
                await endChild()
                try service.register()
                notes.set(plist, forKey: Self.registeredPlist)
                Log.write("BackgroundAgent", "registered; \(registration().rawValue)")
            } else if !inBackground, registration() != .off {
                try await service.unregister()
                Log.write("BackgroundAgent", "no longer registered")
            }
        } catch {
            Log.write("BackgroundAgent", "macOS refused (\(registration().rawValue)): \(error)")
        }
        if registration() == .on {
            await endChild()
        } else {
            wantsChild = true
            startChild()
            if registration() == .needsApproval { makeRoomOnceApproved() }
        }
        return status()
    }

    /// When nothing has answered for a while, without being asked. macOS does not tell an app that
    /// its agent was turned off in Login Items. Nor that launchd has lost the program, which it has
    /// once the app was moved, or deleted and installed again: it then calls the agent enabled and
    /// fails to start it every ten seconds, until it was unregistered and registered anew.
    ///
    /// An engine that is there but does not answer is left alone: it can be busy, and ending it is
    /// for the person to ask (`startAnew`).
    @discardableResult
    public func recover(inBackground: Bool) async -> Status {
        guard Self.engine(at: socket, ours: program.path) == .none else { return status() }
        Log.write("BackgroundAgent", "no engine runs (\(registration().rawValue)); starting it anew")
        return await startAnew(inBackground: inBackground)
    }

    /// For an engine that does not answer. macOS starts an agent that ended by itself, so what is
    /// left is one that hangs, or a registration gone wrong: both end with the registration.
    @discardableResult
    public func startAnew(inBackground: Bool) async -> Status {
        await endChild()
        // Not one that the person turned off in Login Items: that one runs nothing.
        if registration() == .on {
            do {
                try await service.unregister()
            } catch {
                Log.write("BackgroundAgent", "macOS kept the registration: \(error)")
            }
        }
        return await keepCounting(inBackground: inBackground)
    }

    /// Ends what the app runs itself, and returns when it has ended. For the app's own end; the
    /// login agent goes on.
    public func endChild() async {
        wantsChild = false
        retry?.cancel()
        approval?.cancel()
        guard let child else { return }
        try? child.input.close()
        let process = child.process
        let limit = Task { [patience] in
            try await Task.sleep(for: patience)
            if process.isRunning { kill(process.processIdentifier, SIGKILL) }
        }
        await withCheckedContinuation { waiting.append($0) }
        limit.cancel()
    }

    /// The place where the person allows it (`Registration.needsApproval`).
    public nonisolated static func openLoginItems() {
        SMAppService.openSystemSettingsLoginItems()
    }

    /// Not an app that was opened from its disk image, nor one that macOS runs from a copy for
    /// as long as nobody has moved it (translocation). Both are somewhere that only reads, and
    /// gone by the next login.
    static func mayStay(_ program: URL) -> Bool {
        // Not `volumeIsReadOnlyKey`, which says no of the volume that macOS itself is on.
        var volume = statfs()
        return statfs(program.path, &volume) == 0 && volume.f_flags & UInt32(MNT_RDONLY) == 0
    }

    private func registration() -> Registration {
        switch service.status() {
        case .enabled: .on
        case .requiresApproval: .needsApproval
        // `notFound` is what a fresh install reports, and registering works.
        case .notRegistered, .notFound: .off
        @unknown default: .off
        }
    }

    private func startChild() {
        guard wantsChild, child == nil else { return }
        lastStart = .now
        // It would end at once, and this would be done again every ten seconds.
        let running = Self.engine(at: socket, ours: program.path)
        if running != sawRunning { Log.write("BackgroundAgent", "already running: \(running)") }
        sawRunning = running
        guard running == .none else { return startAgainLater() }
        let process = Process()
        let input = Pipe()
        // Or whatever the app starts next would hold it open after the app is gone.
        _ = fcntl(input.fileHandleForWriting.fileDescriptor, F_SETFD, FD_CLOEXEC)
        process.executableURL = program
        process.arguments = ["daemon", "--in-background", "--while-stdin-open"]
            + (widgetFile.map { ["--widget-file", $0] } ?? [])
        process.environment = environment
        process.standardInput = input
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        process.terminationHandler = { [weak self] ended in
            let code = ended.terminationStatus
            Task { await self?.childEnded(code) }
        }
        do {
            try process.run()
            child = Child(process: process, input: input.fileHandleForWriting)
        } catch {
            Log.write("BackgroundAgent", "the engine cannot be started: \(error)")
            startAgainLater()
        }
    }

    private func childEnded(_ code: Int32) {
        child = nil
        waiting.forEach { $0.resume() }
        waiting = []
        // It ends well when another version was put in its place, and then that one is started.
        if wantsChild {
            Log.write("BackgroundAgent", "the engine ended (\(code)); starting it again")
            startAgainLater()
        }
    }

    /// macOS does not say either that the person turned it on again: it starts an engine, which finds
    /// the child in its place and ends, every ten seconds.
    private func makeRoomOnceApproved() {
        approval?.cancel()
        approval = Task { [weak self, between] in
            repeat {
                guard (try? await Task.sleep(for: between * 3)) != nil else { return }
            } while await self?.isStillOff() == true
            guard !Task.isCancelled else { return }
            Log.write("BackgroundAgent", "turned on in Login Items; making room for it")
            await self?.endChild()
        }
    }

    private func isStillOff() -> Bool { registration() == .needsApproval }

    private func startAgainLater() {
        let due = (lastStart ?? .now).advanced(by: between)
        retry?.cancel()
        retry = Task { [weak self] in
            guard (try? await Task.sleep(until: due, clock: .continuous)) != nil else { return }
            await self?.startChild()
        }
    }
}

// MARK: - Who answers

extension BackgroundAgent {
    /// By the process at the other end of the socket, which the kernel names: an engine that is
    /// busy, or of a version that says things differently, is known all the same.
    static func engine(at socket: String, ours: String) -> Engine {
        guard let pid = listener(at: socket) else { return .none }
        // PROC_PIDPATHINFO_MAXSIZE, which Swift does not import.
        var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
        guard length > 0 else { return .another(path: nil) }
        let path = String(decoding: buffer.prefix(Int(length)), as: UTF8.self)
        return path == wholePath(ours) ? .ours : .another(path: path)
    }

    private static func listener(at path: String) -> pid_t? {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let name = Array(path.utf8)
        guard name.count < MemoryLayout.size(ofValue: address.sun_path) else { return nil }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: name) }
        let line = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard line >= 0 else { return nil }
        defer { close(line) }
        let size = socklen_t(MemoryLayout<sockaddr_un>.size)
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(line, $0, size) }
        }
        guard connected == 0 else { return nil }
        var pid: pid_t = 0
        var length = socklen_t(MemoryLayout<pid_t>.size)
        guard getsockopt(line, SOL_LOCAL, LOCAL_PEERPID, &pid, &length) == 0, pid > 0 else { return nil }
        return pid
    }

    /// Without links, as the kernel names files.
    private static func wholePath(_ path: String) -> String {
        guard let whole = realpath(path, nil) else { return path }
        defer { free(whole) }
        return String(cString: whole)
    }
}

// MARK: - macOS

/// What macOS does for it. A seam, as no test may register anything with the Mac it runs on.
public protocol LoginAgentService: Sendable {
    func status() -> SMAppService.Status
    func register() throws
    func unregister() async throws
}

public struct MacLoginAgentService: LoginAgentService {
    public init() {}

    private var agent: SMAppService { .agent(plistName: BackgroundAgent.plistName) }

    public func status() -> SMAppService.Status {
        // lint:allow smappservice-status only BackgroundAgent asks, which is an actor off main
        agent.status
    }

    public func register() throws { try agent.register() }

    public func unregister() async throws { try await agent.unregister() }
}
