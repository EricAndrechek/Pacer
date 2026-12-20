import Foundation
import PacerClient
import PacerCore

/// One switch of the screen that sets Pacer up, in the order that they are worked through.
public enum SetupPart: String, CaseIterable, Identifiable, Sendable {
    case background, limits, notices, command, agents

    public var id: String { rawValue }
}

/// What the person wants of it.
public struct SetupChoices: Equatable, Sendable {
    private var on: Set<SetupPart>

    public init(_ on: Set<SetupPart>) { self.on = on }

    /// For somebody who never had Pacer. Agents stop at a limit only where their person says so.
    public static let usual = SetupChoices([.background, .limits, .notices, .command])

    /// For somebody who never had Pacer, once it is known what the command would ask. Where it
    /// would ask for a password, and macOS says it cannot verify the script, the person is not
    /// met by that on a first launch: the switch is off, and theirs to turn on. Where it is there
    /// already it stays. `distrusts` is a parameter so that a test does not depend on the macOS it
    /// runs on.
    public static func first(command: CommandLink.State, needsPassword: Bool,
                             distrusts: Bool = SetupScreen.macOSDistrustsScripts) -> SetupChoices {
        var choices = usual
        if needsPassword, distrusts, !command.isThere { choices[.command] = false }
        return choices
    }

    /// For somebody who had 0.9: with what they had switched on. What it did not have is on as for
    /// everybody.
    public static func after09(notices: Bool, command: Bool, agents: Bool) -> SetupChoices {
        var choices = usual
        choices[.notices] = notices
        choices[.command] = command
        choices[.agents] = agents
        return choices
    }

    public subscript(_ part: SetupPart) -> Bool {
        get { on.contains(part) }
        set { if newValue { on.insert(part) } else { on.remove(part) } }
    }

    /// Whoever wants nothing of Claude Code's changed for the limits gets nothing for this either, and
    /// without the part in the background nobody would listen most of the time.
    var hasRequests: Bool { self[.limits] && self[.background] }
}

/// Whether macOS lets Pacer show a notice.
public enum NoticePermission: Sendable {
    case notAsked, allowed, refused
}

/// How things are, as macOS, the program in the app and the daemon say. Nil is not known yet.
public struct SetupFound: Equatable, Sendable {
    public var background: BackgroundAgent.Registration?
    /// What the program would change for the switches as they stand.
    public var program: SetupAnswer?
    /// Why the program says nothing.
    public var programTrouble: String?
    public var notices: NoticePermission?
    /// Whether the daemon is to tell of any.
    public var alertsOn: Bool?
    public var command: CommandLink.State?
    public var commandNeedsPassword = true
    /// Telemetry of the person's own, which the program cannot see.
    public var shellTelemetry: ShellStartup.Telemetry?

    public init() {}

    func isThere(_ part: SetupPart) -> Bool {
        switch part {
        case .background: background.map { $0 != .off } ?? false
        case .limits: program?.limits.on == true
        case .notices: alertsOn == true
        case .command: command?.isThere == true
        case .agents: program?.agents.on == true
        }
    }
}

extension CommandLink.State {
    public var isThere: Bool {
        switch self {
        case .on, .homebrew: true
        case .off, .taken: false
        }
    }
}

/// The screen as it is drawn (docs/setup-screen.png). The views add nothing to it.
public struct SetupScreen: Equatable, Sendable {
    public enum Stage: Equatable, Sendable {
        /// Nothing happens yet.
        case choosing
        case working(SetupPart)
        case done
    }

    public struct Row: Equatable, Identifiable, Sendable {
        public let part: SetupPart
        public let title: String
        public let detail: String
        /// The detail is about something that needs the person.
        public var needsYou = false
        /// Has a link to what would be changed.
        public var hasChanges = false
        public let mark: Mark

        public var id: SetupPart { part }
    }

    /// What stands at the end of a row.
    public enum Mark: Equatable, Sendable {
        case `switch`(on: Bool, canChange: Bool)
        case done, working, next
        case button(Button)
    }

    public enum Button: Equatable, Sendable {
        /// Where macOS has its own switch for it.
        case openNoticeSettings, openLoginItems
        case tryAgain(SetupPart)
        /// What the person is to put into a file that Pacer leaves alone.
        case showChanges

        public var title: String {
            switch self {
            case .openNoticeSettings, .openLoginItems: "Open Settings"
            case .tryAgain: "Try Again"
            case .showChanges: "Show"
            }
        }
    }

    /// While the history is read in. The bar looks like something to wait for.
    static let goesOn = "No need to wait: your history comes in by itself."

    public let title: String
    public let subtitle: String
    public let rows: [Row]
    public let progress: HistoryProgress?
    /// What comes with a switch and was left out, below the rows.
    public let note: String?
    public let stage: Stage

    /// `failed` is why something that was wanted is not there, in a sentence, and `busy` the one
    /// that is tried again.
    public init(stage: Stage, choices: SetupChoices, found: SetupFound, failed: [SetupPart: String] = [:],
                busy: SetupPart? = nil, progress: HistoryProgress? = nil) {
        self.stage = stage
        // Before that there is no promise that anything is read.
        self.progress = stage == .choosing ? nil : progress
        rows = SetupPart.allCases.map { part in
            switch stage {
            case .choosing: .choosing(part, choices, found)
            case .working(let at): .working(part, at: at, choices, found)
            case .done where part == busy: .working(part, at: part, choices, found)
            case .done: .done(part, choices, found, failed[part])
            }
        }
        note = stage == .done ? Self.leftOut(choices, found, failed) : nil
        switch stage {
        case .choosing:
            title = "Set up Pacer"
            subtitle = "You can change all of this later in Settings."
        case .working:
            title = "Setting up…"
            subtitle = "macOS may ask you a question or two."
        case .done:
            let open = rows.filter(\.needsYou).count
            // What is still read in is no reason to stay.
            title = open > 0 ? "Almost done" : note == nil ? "All set" : "Set up, but for one thing"
            subtitle = switch open {
            case 0: progress == nil ? "You can change all of this later in Settings." : Self.goesOn
            case 1: "One thing needs you."
            case 2: "Two things need you."
            case 3: "Three things need you."
            case 4: "Four things need you."
            default: "Five things need you."
            }
        }
    }
}

extension SetupScreen {
    /// The telemetry lines have no switch of their own here: they come with the limits where Pacer
    /// counts in the background. So where they do not, nothing else would say it.
    private static func leftOut(_ choices: SetupChoices, _ found: SetupFound, _ failed: [SetupPart: String]) -> String? {
        guard choices.hasRequests, let requests = found.program?.requests, !requests.on,
              // The row says it, of all that was to go into that file.
              failed[.limits] == nil, found.program?.byHand.isEmpty == true else { return nil }
        let why = RequestsApart.why(requests, shell: found.shellTelemetry, inBackground: found.background != .off)
        return "Requests that are in no transcript stay uncounted. " + (why ?? "Pacer's engine did not say why.")
    }
}

// MARK: - A row

extension SetupPart {
    var title: String {
        switch self {
        case .background: "Count in the background"
        case .limits: "Show your limits"
        case .notices: "Notify me near a limit"
        case .command: "Add the pacer command"
        case .agents: "Let agents wait at a limit"
        }
    }
}

extension SetupScreen {
    /// macOS 27 says of every script that asks for the password that it "could not verify this script is
    /// free of malware", and leaves out what the script is for. Before, it showed Pacer's words.
    public static var macOSDistrustsScripts: Bool {
        if #available(macOS 27, *) { return true }
        return false
    }

    static var passwordWarning: String {
        if macOSDistrustsScripts { return "Needs your password: macOS cannot verify the script, which only adds a link." }
        return "Asks for your password once."
    }
}

private extension SetupScreen.Row {
    init(_ part: SetupPart, _ detail: String, _ mark: SetupScreen.Mark, needsYou: Bool = false, hasChanges: Bool = false) {
        self.init(part: part, title: part.title, detail: detail, needsYou: needsYou, hasChanges: hasChanges, mark: mark)
    }

    /// What it is, before anything is done.
    static func about(_ part: SetupPart, _ found: SetupFound) -> String {
        switch part {
        case .background: "Starts when you log in, also while Pacer is closed."
        // A plugin, and where somebody listens all the time also that it tells of each request.
        case .limits: "Adds to Claude Code's settings."
        case .notices: found.notices == .allowed ? "From 75% on. You can change that in Settings." : "macOS asks you to allow it."
        case .command:
            switch found.command {
            case .homebrew?: "Homebrew has added it."
            case .on?: "For the terminal and for agents."
            default: "For the terminal and for agents." + (found.commandNeedsPassword ? " " + SetupScreen.passwordWarning : "")
            }
        case .agents: "They stop cleanly, and go on when there is room again."
        }
    }

    /// Both plugins are in one file, so there is one link to what changes in it.
    private static func partWithChanges(_ choices: SetupChoices, _ found: SetupFound) -> SetupPart? {
        guard let program = found.program, !program.changes.isEmpty || !program.byHand.isEmpty else { return nil }
        return choices[.limits] || program.limits.on || !choices[.agents] ? .limits : .agents
    }

    static func choosing(_ part: SetupPart, _ choices: SetupChoices, _ found: SetupFound) -> Self {
        let mark = SetupScreen.Mark.switch(on: choices[part], canChange: true)
        func trouble(_ text: String) -> Self { Self(part, text, mark, needsYou: true) }
        switch part {
        case .limits:
            let isSaid = found.programTrouble ?? (choices[.limits] ? found.program?.limits.trouble : nil)
            if let isSaid { return trouble(isSaid) }
            return Self(part, about(part, found), mark, hasChanges: part == partWithChanges(choices, found))
        case .command:
            switch found.command {
            case .taken(let path)?:
                return Self(part, "Another pacer is at \(path). It stays.", .switch(on: false, canChange: false))
            // It is not ours to take away.
            case .homebrew?: return Self(part, about(part, found), .switch(on: true, canChange: false))
            default: break
            }
        case .agents where choices[.agents]:
            if let isSaid = found.program?.agents.trouble { return trouble(isSaid) }
            return Self(part, about(part, found), mark, hasChanges: part == partWithChanges(choices, found))
        case .notices where choices[.notices] && found.notices == .refused:
            return trouble(isRefused)
        default: break
        }
        return Self(part, about(part, found), mark)
    }

    static func working(_ part: SetupPart, at: SetupPart, _ choices: SetupChoices, _ found: SetupFound) -> Self {
        guard choices[part] else { return Self(part, "Off.", .switch(on: false, canChange: false)) }
        let order = SetupPart.allCases
        let (here, now) = (order.firstIndex(of: part) ?? 0, order.firstIndex(of: at) ?? 0)
        if here < now { return Self(part, about(part, found), .done) }
        if here > now { return Self(part, "Next.", .next) }
        let detail = switch part {
        case .notices where found.notices != .allowed: "Waiting for your answer to macOS."
        case .command where found.command == .off && found.commandNeedsPassword: "Waiting for your password."
        default: about(part, found)
        }
        return Self(part, detail, .working)
    }

    static func done(_ part: SetupPart, _ choices: SetupChoices, _ found: SetupFound, _ failed: String?) -> Self {
        let mark = SetupScreen.Mark.switch(on: choices[part], canChange: true)
        func asks(_ detail: String, _ button: SetupScreen.Button) -> Self {
            Self(part, detail, .button(button), needsYou: true)
        }
        // Also of something that was to go and is still there.
        if let failed { return asks(failed, .tryAgain(part)) }
        guard choices[part] else { return .choosing(part, choices, found) }
        switch part {
        case .background:
            if found.background == .needsApproval { return asks(isRefused, .openLoginItems) }
            return Self(part, "On, also after you log in again.", mark)
        case .limits:
            if let file = found.program?.byHand.first { return asks(isByHand(file), .showChanges) }
            if let isSaid = found.program?.limits.trouble { return asks(isSaid, .tryAgain(part)) }
            return Self(part, "Shown from your next Claude Code session on.", mark)
        case .notices:
            if found.notices != .allowed { return asks(isRefused, .openNoticeSettings) }
            return Self(part, about(part, found), mark)
        case .command:
            switch found.command {
            case .homebrew?, .taken?: return .choosing(part, choices, found)
            default: return Self(part, "Added.", mark)
            }
        case .agents:
            if let isSaid = found.program?.agents.trouble { return asks(isSaid, .tryAgain(part)) }
            if let file = found.program?.byHand.first { return asks(isByHand(file), .showChanges) }
            return Self(part, "From your next Claude Code session on.", mark)
        }
    }

    private static let isRefused = "Turned off for Pacer in System Settings."

    private static func isByHand(_ file: SetupAnswer.ByHand) -> String {
        "Pacer left \(file.path) alone. You can add it."
    }
}

// MARK: - The history

/// How far Pacer is with what it reads in.
public struct HistoryProgress: Equatable, Sendable {
    public let text: String
    /// From 0 to 1. Nil where nobody can say.
    public let share: Double?
    /// Not just what came since the engine ran last.
    public let isLong: Bool

    public init(text: String, share: Double?, isLong: Bool = true) {
        self.text = text
        self.share = share
        self.isLong = isLong
    }

    /// Nil once all of it is here. `waitsForOld` is that an older Pacer's history comes after it.
    public init?(_ store: Store, waitsForOld: Bool) {
        if !store.isRead {
            guard let reading = store.reading, reading.of > 0 else {
                self.init(text: "Reading your history", share: nil, isLong: false)
                return
            }
            self.init(text: "Reading your history: \(reading.files.formatted()) of \(reading.of.formatted()) files",
                      share: min(1, Double(reading.files) / Double(reading.of)), isLong: reading.of > 100)
        } else if let last = store.imported, let doing = last.doing {
            let percent = last.share.map { " \(SafeInt.value(($0 * 100).rounded(.down)))%" }
            self.init(text: doing + (percent ?? ""), share: last.share)
        } else if waitsForOld {
            self.init(text: "Copying your old history…", share: 0)
        } else {
            return nil
        }
    }
}
