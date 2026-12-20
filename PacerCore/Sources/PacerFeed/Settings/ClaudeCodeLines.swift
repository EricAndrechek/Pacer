import PacerClient
import PacerCore

/// One thing that Pacer puts into Claude Code's settings.
public enum ClaudeCodePart: String, CaseIterable, Identifiable, Sendable {
    case limits, requests, agents

    public var id: String { rawValue }
}

extension ClaudeCodePart {
    var title: String {
        switch self {
        case .limits: "Show your limits"
        case .requests: "Count each request Claude Code makes"
        case .agents: "Let agents wait at a limit"
        }
    }

    /// Whether it is in the settings now.
    func isOn(_ now: SetupAnswer) -> Bool {
        switch self {
        case .limits: now.limits.on
        case .requests: now.requests?.on == true
        case .agents: now.agents.on
        }
    }
}

extension SetupWish {
    static let all = SetupWish(limits: true, agents: true, requests: true)

    /// That all of it stays as it is.
    init(asIs now: SetupAnswer) {
        self.init(limits: now.limits.on, agents: now.agents.on, requests: now.requests?.on == true)
    }

    subscript(_ part: ClaudeCodePart) -> Bool {
        get {
            switch part {
            case .limits: limits
            case .requests: requests
            case .agents: agents
            }
        }
        set {
            switch part {
            case .limits: limits = newValue
            case .requests: requests = newValue
            case .agents: agents = newValue
            }
        }
    }
}

/// How it is with Claude Code's settings, as the program in the app says it, and what that one
/// cannot see.
public struct ClaudeCodeFound: Equatable, Sendable {
    /// With all of it wanted, as it then says of each why it cannot be.
    public var answer: SetupAnswer
    /// Telemetry of the person's own.
    public var shell: ShellStartup.Telemetry?
    /// The copy of a skill that 0.9 gave agents, which goes on working.
    public var hasOldCopy: Bool
    /// The plugin for agents as GitHub has it, which is another one than the app's.
    public var hasPluginFromGitHub: Bool
    /// What is there is not as this Pacer would write it, as after another program had its port.
    public var isOutOfDate: Bool

    public init(_ answer: SetupAnswer, shell: ShellStartup.Telemetry? = nil, hasOldCopy: Bool = false,
                hasPluginFromGitHub: Bool = false, isOutOfDate: Bool = false) {
        self.answer = answer
        self.shell = shell
        self.hasOldCopy = hasOldCopy
        self.hasPluginFromGitHub = hasPluginFromGitHub
        self.isOutOfDate = isOutOfDate
    }
}

/// What the card "Claude Code" in Settings says: how each thing is, and never what was once wanted.
public struct ClaudeCodeLines: Equatable, Sendable {
    public struct Row: Equatable, Identifiable, Sendable {
        public let part: ClaudeCodePart
        public let title: String
        /// What it does, or why it does not.
        public let detail: String
        public let needsYou: Bool
        public let isOn: Bool
        public let canChange: Bool
        /// It is being written.
        public let isBusy: Bool

        public var id: ClaudeCodePart { part }
    }

    /// A switch that was pressed. It stands where the person put it until it is known how things are.
    public struct Move: Equatable, Sendable {
        /// Nil for what puts right what is there and turns no switch.
        let part: ClaudeCodePart?
        let on: Bool
        /// After their yes.
        let isWriting: Bool

        public init(part: ClaudeCodePart?, on: Bool, isWriting: Bool = false) {
            self.part = part
            self.on = on
            self.isWriting = isWriting
        }
    }

    public let rows: [Row]
    public let hasOldCopy: Bool
    public let isOutOfDate: Bool

    /// `inBackground` is nil until macOS has said it, and `failed` why something that was pressed
    /// did not become so.
    public init(_ found: ClaudeCodeFound, inBackground: Bool?, move: Move? = nil, failed: [ClaudeCodePart: String] = [:]) {
        hasOldCopy = found.hasOldCopy
        isOutOfDate = found.isOutOfDate
        rows = ClaudeCodePart.allCases.map { part in
            let isOn = part.isOn(found.answer)
            let says = Self.says(part, isOn: isOn, found, inBackground: inBackground)
            return Row(
                part: part, title: part.title, detail: failed[part] ?? says.detail,
                needsYou: failed[part] != nil || says.needsYou,
                isOn: move?.part == part ? move?.on == true : isOn,
                canChange: says.canChange && move == nil,
                isBusy: move?.part == part && move?.isWriting == true)
        }
    }

    private typealias Says = (detail: String, needsYou: Bool, canChange: Bool)

    private static func says(_ part: ClaudeCodePart, isOn: Bool, _ found: ClaudeCodeFound, inBackground: Bool?) -> Says {
        let answer = found.answer
        switch part {
        case .limits:
            if !isOn, answer.statuslineStep == true { return ("Your statusline tells Pacer of them.", false, true) }
            if let trouble = answer.limits.trouble { return (trouble, isOn, true) }
            return ("A plugin in Claude Code tells Pacer of them.", false, true)
        case .agents:
            if let trouble = answer.agents.trouble { return (trouble, isOn, true) }
            if !isOn, found.hasPluginFromGitHub { return ("They do, by Pacer's plugin from GitHub.", false, true) }
            if !isOn, found.hasOldCopy { return ("Agents use the copy from Pacer 0.9.", false, true) }
            return ("They stop cleanly, and go on when there is room again.", false, true)
        case .requests:
            return requests(isOn: isOn, found, inBackground: inBackground)
        }
    }

    private static func requests(isOn: Bool, _ found: ClaudeCodeFound, inBackground: Bool?) -> Says {
        // On can always be turned off again.
        if isOn {
            if let shell = found.shell {
                return ("\(shell.name) in \(shell.path) has no effect on Claude Code while this is on.", true, true)
            }
            if inBackground == false {
                return ("Pacer hears of them only while it is open: “Keep counting in the background” is off.", true, true)
            }
        } else {
            guard let requests = found.answer.requests else {
                return ("Pacer's engine does not say whether it is on.", false, false)
            }
            if let why = RequestsApart.why(requests, shell: found.shell, inBackground: inBackground ?? true) {
                return (why, false, false)
            }
        }
        return ("Also those in no transcript. Claude Code tells only Pacer, on this Mac.", false, inBackground != nil)
    }
}
