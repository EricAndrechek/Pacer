import Observation
import PacerClient
import PacerCore

/// What the switches need of this Mac. A seam, as no test and no picture may come near somebody's
/// Claude Code.
public struct ClaudeCodeTools: Sendable {
    public var look: @Sendable (SetupWish) async throws -> SetupAnswer
    public var setUp: @Sendable (SetupWish) async throws -> SetupAnswer
    public var shellTelemetry: @Sendable () async -> ShellStartup.Telemetry?
    /// What agents had before the app's own plugin.
    public var before: @Sendable () async -> (copy: Bool, pluginFromGitHub: Bool)

    public init(
        look: @escaping @Sendable (SetupWish) async throws -> SetupAnswer,
        setUp: @escaping @Sendable (SetupWish) async throws -> SetupAnswer,
        shellTelemetry: @escaping @Sendable () async -> ShellStartup.Telemetry?,
        before: @escaping @Sendable () async -> (copy: Bool, pluginFromGitHub: Bool)
    ) {
        self.look = look
        self.setUp = setUp
        self.shellTelemetry = shellTelemetry
        self.before = before
    }
}

/// The switches for what Pacer puts into Claude Code's settings. Pressing one only asks: what would
/// be written is shown, and `write` is the only thing that does it.
@MainActor
@Observable
public final class ClaudeCodeSwitches {
    /// What is written if they say yes.
    public struct Question: Equatable, Sendable {
        /// Nil where everything stays on or off, and only what is there is put right.
        public let part: ClaudeCodePart?
        public let on: Bool
        public let changes: SetupChanges
        /// What the button says. Nil where there is only something that the person can write themselves.
        public let yes: String?
        /// It is another one than they were shown a moment ago.
        public let isNew: Bool
        let wish: SetupWish
    }

    private enum Step: Equatable {
        case still
        case asking(Question)
        case moving(ClaudeCodeLines.Move)
    }

    /// Nil until it was looked.
    public private(set) var found: ClaudeCodeFound?
    /// Why it is not known how things are, or why they could not be put right.
    public private(set) var trouble: String?
    private var step = Step.still
    private var failed: [ClaudeCodePart: String] = [:]

    @ObservationIgnored private let tools: ClaudeCodeTools
    /// An answer that a later one has overtaken is dropped.
    @ObservationIgnored private var reads = 0
    /// After their yes, until it is known that the lines are still those they saw.
    @ObservationIgnored private var isChecking = false

    public init(tools: ClaudeCodeTools) {
        self.tools = tools
    }

    public var question: Question? {
        if case .asking(let question) = step { question } else { nil }
    }

    public func lines(inBackground: Bool?) -> ClaudeCodeLines? {
        let move: ClaudeCodeLines.Move? = switch step {
        case .still: nil
        case .asking(let question): .init(part: question.part, on: question.on)
        case .moving(let move): move
        }
        return found.map { ClaudeCodeLines($0, inBackground: inBackground, move: move, failed: failed) }
    }

    // MARK: - Looking

    /// How things are. Not while somebody is at one of the switches.
    public func look() async {
        guard step == .still else { return }
        do {
            try await read()
        } catch {
            trouble = SetupTrouble(error).sentence
        }
    }

    @discardableResult
    private func read() async throws -> SetupAnswer {
        reads += 1
        let mine = reads
        async let shell = tools.shellTelemetry()
        async let before = tools.before()
        let answer = try await tools.look(.all)
        let asIs = SetupWish(asIs: answer)
        // An engine that does not say whether the lines are there would be told to take them out.
        let isOutOfDate = answer.requests == nil ? false : try await !tools.look(asIs).changes.isEmpty
        let found = await ClaudeCodeFound(answer, shell: shell, hasOldCopy: before.copy,
                                          hasPluginFromGitHub: before.pluginFromGitHub, isOutOfDate: isOutOfDate)
        guard mine == reads else { return answer }
        // Somebody has done it by hand meanwhile.
        if let old = self.found?.answer {
            for part in ClaudeCodePart.allCases where part.isOn(old) != part.isOn(answer) { failed[part] = nil }
        }
        self.found = found
        trouble = nil
        return answer
    }

    // MARK: - Asking

    /// Shows what it would write. Nothing is changed by it.
    public func turn(_ part: ClaudeCodePart, _ on: Bool) async {
        guard step == .still else { return }
        failed[part] = nil
        step = .moving(.init(part: part, on: on))
        do {
            // Anew, as somebody can have changed the file since the page was opened.
            let now = try await read()
            guard part.isOn(now) != on else { return step = .still }
            if part == .requests, on, let why = RequestsApart.why(now.requests, shell: found?.shell, inBackground: true) {
                failed[part] = why
                return step = .still
            }
            var wish = SetupWish(asIs: now)
            wish[part] = on
            let answer = try await tools.look(wish)
            if let question = question(part, on, wish, answer) { return step = .asking(question) }
            failed[part] = whyNot(part, on, answer)
        } catch {
            failed[part] = SetupTrouble(error).sentence
        }
        step = .still
    }

    /// Shows what puts right what is there, with every switch as it is.
    public func putRight() async {
        guard step == .still else { return }
        step = .moving(.init(part: nil, on: true))
        do {
            let wish = SetupWish(asIs: try await read())
            if let question = question(nil, true, wish, try await tools.look(wish)) { return step = .asking(question) }
        } catch {
            trouble = SetupTrouble(error).sentence
        }
        step = .still
    }

    public func cancel() {
        if case .asking = step { step = .still }
    }

    /// Nil where there is nothing to write for anybody.
    private func question(_ part: ClaudeCodePart?, _ on: Bool, _ wish: SetupWish, _ answer: SetupAnswer, isNew: Bool = false) -> Question? {
        guard !answer.changes.isEmpty || !answer.byHand.isEmpty else { return nil }
        let yes = part == nil ? "Put It Right" : on ? "Turn On" : "Turn Off"
        return Question(part: part, on: on, changes: SetupChanges(answer), yes: answer.changes.isEmpty ? nil : yes,
                        isNew: isNew, wish: wish)
    }

    // MARK: - Writing

    /// Writes what the question shows. Only their press calls it.
    public func write() async {
        guard case .asking(let seen) = step, seen.yes != nil, !isChecking else { return }
        isChecking = true
        defer { isChecking = false }
        var why: String?
        do {
            let answer = try await tools.look(seen.wish)
            // They said no meanwhile.
            guard step == .asking(seen) else { return }
            let now = question(seen.part, seen.on, seen.wish, answer, isNew: true)
            if let now, now.changes != seen.changes { return step = .asking(now) }
            step = .moving(.init(part: seen.part, on: seen.on, isWriting: true))
            // Without any, somebody has done it meanwhile.
            if now != nil { why = whyNot(seen.part, seen.on, try await tools.setUp(seen.wish)) }
        } catch {
            guard step != .still else { return }
            why = SetupTrouble(error).sentence
        }
        do {
            try await read()
        } catch {
            why = why ?? SetupTrouble(error).sentence
        }
        if let part = seen.part { failed[part] = why } else { trouble = why }
        step = .still
    }

    /// Why it is not as it was wanted. Nil where it is.
    private func whyNot(_ part: ClaudeCodePart?, _ on: Bool, _ answer: SetupAnswer) -> String? {
        if let first = answer.done?.failed.first { return first.sentence }
        guard let part, part.isOn(answer) != on else { return nil }
        if let file = answer.byHand.first { return "Pacer left \(file.path) alone: \(file.why)." }
        let why = switch part {
        case .limits: answer.limits.trouble
        case .agents: answer.agents.trouble
        case .requests: RequestsApart.why(answer.requests, shell: found?.shell, inBackground: true)
        }
        return why ?? "It is still \(on ? "off" : "on"), and Pacer's engine did not say why."
    }
}

extension SetupAnswer.Done.Failed {
    var sentence: String { [path.map { "\($0):" }, why].compactMap { $0 }.joined(separator: " ") }
}
