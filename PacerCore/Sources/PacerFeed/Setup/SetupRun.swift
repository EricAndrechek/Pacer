import Foundation
import Observation
import PacerClient
import PacerCore

/// What setting up needs of this Mac. A seam, as no test and no render may ask macOS for anything
/// or come near somebody's Claude Code.
public struct SetupTools: Sendable {
    /// Who keeps the engine running, as macOS has it.
    public var background: @Sendable () async -> BackgroundAgent.Registration
    public var countInBackground: @Sendable (Bool) async -> BackgroundAgent.Registration
    public var noticePermission: @Sendable () async -> NoticePermission
    /// Has macOS ask, where it has not yet, and waits for the answer.
    public var askForNotices: @Sendable () async -> NoticePermission
    public var command: @Sendable () async -> (state: CommandLink.State, needsPassword: Bool)
    /// Throws a `SetupTrouble`.
    public var addCommand: @Sendable (Bool) async throws -> Void
    public var look: @Sendable (SetupWish) async throws -> SetupAnswer
    public var setUp: @Sendable (SetupWish) async throws -> SetupAnswer
    /// Of the person's own, in what starts their shell.
    public var shellTelemetry: @Sendable () async -> ShellStartup.Telemetry?

    public init(
        background: @escaping @Sendable () async -> BackgroundAgent.Registration,
        countInBackground: @escaping @Sendable (Bool) async -> BackgroundAgent.Registration,
        noticePermission: @escaping @Sendable () async -> NoticePermission,
        askForNotices: @escaping @Sendable () async -> NoticePermission,
        command: @escaping @Sendable () async -> (state: CommandLink.State, needsPassword: Bool),
        addCommand: @escaping @Sendable (Bool) async throws -> Void,
        look: @escaping @Sendable (SetupWish) async throws -> SetupAnswer,
        setUp: @escaping @Sendable (SetupWish) async throws -> SetupAnswer,
        shellTelemetry: @escaping @Sendable () async -> ShellStartup.Telemetry?
    ) {
        self.background = background
        self.countInBackground = countInBackground
        self.noticePermission = noticePermission
        self.askForNotices = askForNotices
        self.command = command
        self.addCommand = addCommand
        self.look = look
        self.setUp = setUp
        self.shellTelemetry = shellTelemetry
    }
}

/// Why something was not done, in a sentence for the person.
public struct SetupTrouble: Error, Equatable, Sendable {
    public let sentence: String
    public init(_ sentence: String) { self.sentence = sentence }

    init(_ error: any Error) {
        switch error {
        case let trouble as SetupTrouble: self = trouble
        case let trouble as PacerProgramError: self.init(trouble.sentence)
        case let trouble as PacerClientError: self.init(trouble.whyNotSaved)
        default: self.init(error.localizedDescription)
        }
    }
}

/// Sets Pacer up: what the person chose, one part after the other. Nothing is changed before
/// `setUp`, which only their button calls.
@MainActor
@Observable
public final class SetupRun {
    public private(set) var stage = SetupScreen.Stage.choosing
    public private(set) var found = SetupFound()
    public private(set) var choices = SetupChoices.usual
    /// Nil until it was looked how things are, which takes a moment.
    public private(set) var isReady = false

    /// Somebody has said whether there are to be alerts, here or before.
    private var alertsAreSaid = false
    private var failed: [SetupPart: String] = [:]
    /// The one that is tried again.
    private var busy: SetupPart?

    @ObservationIgnored private let tools: SetupTools
    @ObservationIgnored private let client: PacerClient
    /// How often the daemon is asked again while it is starting.
    @ObservationIgnored private let patience: Int
    /// The last wish that somebody asked the program about. An older answer is dropped.
    @ObservationIgnored private var asked: SetupWish?

    public init(tools: SetupTools, client: PacerClient, patience: Int = 40) {
        self.tools = tools
        self.client = client
        self.patience = patience
    }

    public func screen(_ progress: HistoryProgress?) -> SetupScreen {
        SetupScreen(stage: stage, choices: choices, found: found, failed: failed, busy: busy, progress: progress)
    }

    // MARK: - Looking

    /// How things are. `first` is what the switches are to be. What is there already is on as well:
    /// after "Not Now" it can have been turned on in Settings.
    public func look(first: SetupChoices) async {
        async let background = tools.background()
        async let notices = tools.noticePermission()
        async let command = tools.command()
        async let alerts = try? client.setting(.alertsOn)
        async let shell = tools.shellTelemetry()
        found.background = await background
        found.notices = await notices
        (found.command, found.commandNeedsPassword) = await command
        if let alerts = await alerts {
            found.alertsOn = alerts.value?.bool ?? found.alertsOn
            alertsAreSaid = alerts.saidAt != nil
        }
        found.shellTelemetry = await shell
        choices = first
        // It says which of the two plugins are on, whatever is wanted.
        await askProgram(wish)
        for part in SetupPart.allCases where found.isThere(part) { choices[part] = true }
        if asked != wish { await askProgram(wish) }
        isReady = true
    }

    /// When the person comes back from System Settings.
    public func lookAgain() async {
        guard isReady, stage == .done || stage == .choosing else { return }
        found.background = await tools.background()
        found.notices = await tools.noticePermission()
        (found.command, found.commandNeedsPassword) = await tools.command()
    }

    private func askProgram(_ wish: SetupWish) async {
        asked = wish
        do {
            let answer = try await tools.look(wish)
            guard asked == wish else { return }
            (found.program, found.programTrouble) = (answer, nil)
        } catch {
            guard asked == wish else { return }
            found.programTrouble = SetupTrouble(error).sentence
        }
    }

    // MARK: - Choosing

    public func choose(_ part: SetupPart, _ on: Bool) {
        guard choices[part] != on else { return }
        choices[part] = on
        failed[part] = nil
        // Another wish is another round: what it changes is shown before it is done.
        if stage == .done { stage = .choosing }
        guard asked != wish else { return }
        Task { await askProgram(wish) }
    }

    private var wish: SetupWish {
        SetupWish(limits: choices[.limits], agents: choices[.agents],
                  requests: choices.hasRequests && found.shellTelemetry == nil)
    }

    // MARK: - Doing it

    public func setUp() async {
        if case .working = stage { return }
        failed = [:]
        for part in SetupPart.allCases {
            stage = .working(part)
            await work(on: part)
        }
        stage = .done
    }

    public func tryAgain(_ part: SetupPart) async {
        guard stage == .done, busy == nil else { return }
        busy = part
        failed[part] = nil
        await work(on: part)
        busy = nil
    }

    private func work(on part: SetupPart) async {
        do {
            try await act(on: part)
        } catch {
            failed[part] = SetupTrouble(error).sentence
        }
    }

    private func act(on part: SetupPart) async throws {
        let wanted = choices[part]
        switch part {
        case .background:
            let now = await tools.countInBackground(wanted)
            found.background = now
            if wanted, now == .off { throw SetupTrouble("macOS did not add Pacer to what starts when you log in.") }
        case .limits:
            // The other plugin stays as it is until its own turn.
            try await setUpClaude(.init(limits: wanted, agents: found.program?.agents.on ?? false, requests: hasRequests))
        case .agents:
            guard wanted != found.program?.agents.on else { return }
            try await setUpClaude(.init(limits: choices[.limits], agents: wanted, requests: hasRequests))
        case .notices:
            if wanted { found.notices = await tools.askForNotices() }
            // A no is said too where nobody has said anything yet, or the old Pacer's alerts would be
            // switched on once its history is here (`HistoryIntake`).
            guard wanted != found.alertsOn ?? false || !alertsAreSaid else { return }
            // Also after a no to macOS: once it is allowed there, nothing more is to be done here.
            try await setAlerts(wanted)
            (found.alertsOn, alertsAreSaid) = (wanted, true)
        case .command:
            if wanted != found.command?.isThere ?? false { try await tools.addCommand(wanted) }
            (found.command, found.commandNeedsPassword) = await tools.command()
        }
    }

    /// Not where macOS did not let the engine into the background: nobody would listen.
    private var hasRequests: Bool { wish.requests && found.background != .off }

    private func setUpClaude(_ wish: SetupWish) async throws {
        asked = wish
        let answer = try await tools.setUp(wish)
        (found.program, found.programTrouble) = (answer, nil)
        if let first = answer.done?.failed.first {
            throw SetupTrouble(first.sentence)
        }
    }

    /// The engine may have been started a moment ago.
    private func setAlerts(_ on: Bool) async throws {
        for _ in 1..<patience {
            do {
                try await client.set(.alertsOn, to: .bool(on))
                return
            } catch PacerClientError.away {
                try await Task.sleep(for: .milliseconds(500))
            }
        }
        try await client.set(.alertsOn, to: .bool(on))
    }
}
