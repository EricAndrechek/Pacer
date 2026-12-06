import Foundation

/// Reads one transcript line's metadata rows (#275): a user record's turn
/// start or tool results, an assistant record's tool uses. Pure, no IO.
///
/// The line scanner's half of the metadata; `ArchiveImporter.metadataSQL` is
/// the bulk importer's, rule for rule, and `ArchiveMetadataTests` holds the two
/// to the same rows. Fields are read as the #543 observations are: a value of
/// another JSON type than the field's reads nil, and an unknown label is kept
/// as written. A line that does not read whole makes no rows (rule 6).
///
/// What a line makes:
/// - **A user record whose content holds a `tool_result` block** makes one
///   `ToolResultRow` per such block, and no turn start: it is the tool's
///   answer, not a turn's beginning.
/// - **Any other user record** makes one `TurnStartRow`, if it has a
///   timestamp and a `uuid` in the canonical 8-4-4-4-12 form (the row's
///   identity; a line without one could not be told from its replays).
/// - **An assistant record** makes one `ToolUseRow` per `tool_use` block of
///   its content.
///
/// Text is measured, never kept: a message's or result's characters, a tool
/// input's string characters. A notification's tags are read for its kind,
/// status and ids (`notification`); its summary, which quotes the Monitor's
/// or command's description, and its event text stay in the transcript.
public enum TranscriptMetadataExtractor {

    /// One line's rows.
    public struct LineRows: Sendable, Equatable {
        public var turnStart: TurnStartRow?
        public var toolUses: [ToolUseRow] = []
        public var toolResults: [ToolResultRow] = []

        public init() {}

        public var isEmpty: Bool { turnStart == nil && toolUses.isEmpty && toolResults.isEmpty }
    }

    public static func rows(in line: Data, fileKind: String?) -> LineRows {
        line.withUnsafeBytes { rows(in: $0, fileKind: fileKind) }
    }

    public static func rows(in line: String, fileKind: String?) -> LineRows {
        rows(in: Data(line.utf8), fileKind: fileKind)
    }

    /// `line` is one complete line, without its newline.
    public static func rows(in line: UnsafeRawBufferPointer, fileKind: String?) -> LineRows {
        let out = LineRows()
        guard var r = JSONBytes(line), r.enterObject() else { return out }
        var kind: Kind?
        var header = Header()
        var user: UserMessage?
        var assistant: AssistantMessage?
        // A `message` met before `type`: skipped, then read once the kind is known.
        var pendingMessage: (start: Int, end: Int)?
        while let key = r.nextKey() {
            switch topKey(r, key) {
            case .type:
                guard let token = r.string() else { continue }
                if r.equals(token, "user") { kind = .user }
                else if r.equals(token, "assistant") { kind = .assistant }
                else { return out }
            case .message:
                switch kind {
                case .user: user = userMessage(&r)
                case .assistant: assistant = assistantMessage(&r)
                case nil:
                    _ = r.peek()
                    let start = r.i
                    r.skipValue()
                    pendingMessage = (start, r.i)
                }
            case .timestamp: header.timestamp = r.text()
            case .uuid: header.uuid = r.text()
            case .sessionId: header.sessionId = r.text()
            case .agentId: header.agentId = r.text()
            case .entrypoint: header.entrypoint = label(r.text())
            case .promptSource: header.promptSource = label(r.text())
            case .turnOrigin: header.turnOrigin = label(r.text())
            case .scheduledTaskId: header.scheduledTaskId = label(r.text())
            case .wakeupSource: header.wakeupSource = label(r.text())
            case .requestId: header.requestId = r.text()
            case .isSidechain: header.isSidechain = r.bool()
            case .isMeta: header.isMeta = r.bool()
            case .isCompactSummary: header.isCompactSummary = r.bool()
            case .origin: header.originKind = originKind(&r)
            case nil: r.skipValue()
            }
        }
        guard !r.failed, let kind,
              let stamp = header.timestamp, let micros = JSONLLineParser.timestampMicros(stamp)
        else { return out }
        if let pending = pendingMessage {
            var sub = r.sub(pending.start, pending.end)
            switch kind {
            case .user: user = userMessage(&sub)
            case .assistant: assistant = assistantMessage(&sub)
            }
            guard !sub.failed else { return out }
        }
        switch kind {
        case .user: return userRows(header, micros, user, fileKind)
        case .assistant: return assistantRows(header, micros, assistant, fileKind)
        }
    }

    // MARK: - Rows

    private static func userRows(_ h: Header, _ micros: Int64, _ m: UserMessage?, _ fileKind: String?) -> LineRows {
        var out = LineRows()
        if let m, m.hasToolResult {
            for result in m.results {
                var row = ToolResultRow(timestampMicros: micros, toolUseId: result.toolUseId)
                row.sessionId = h.sessionId
                row.fileKind = fileKind
                row.isSidechain = h.isSidechain
                row.agentId = h.agentId
                row.resultChars = result.chars
                row.isError = result.isError
                out.toolResults.append(row)
            }
            return out
        }
        guard let uuid = h.uuid, isCanonicalUUID(uuid) else { return out }
        var row = TurnStartRow(timestampMicros: micros, uuid: uuid.lowercased())
        row.sessionId = h.sessionId
        row.fileKind = fileKind
        row.isSidechain = h.isSidechain
        row.agentId = h.agentId
        row.entrypoint = h.entrypoint
        row.originKind = h.originKind
        row.promptSource = h.promptSource
        row.turnOrigin = h.turnOrigin
        row.scheduledTaskId = h.scheduledTaskId
        row.wakeupSource = h.wakeupSource
        row.isMeta = h.isMeta
        row.isCompactSummary = h.isCompactSummary
        row.textChars = m?.textChars
        if let n = m?.notification {
            row.notificationKind = n.kind
            row.notificationStatus = n.status
            row.notificationTaskId = n.taskId
            row.notificationToolUseId = n.toolUseId
        }
        out.turnStart = row
        return out
    }

    private static func assistantRows(_ h: Header, _ micros: Int64, _ m: AssistantMessage?,
                                      _ fileKind: String?) -> LineRows {
        var out = LineRows()
        guard let m else { return out }
        let turnKey: String? = {
            guard let id = m.messageId, let request = h.requestId else { return nil }
            return "\(id):\(request)"
        }()
        for use in m.uses {
            var row = ToolUseRow(timestampMicros: micros, toolUseId: use.id)
            row.sessionId = h.sessionId
            row.fileKind = fileKind
            row.isSidechain = h.isSidechain
            row.agentId = h.agentId
            row.turnKey = turnKey
            row.name = label(use.name)
            // From the whole name, then capped like any label: the bulk importer
            // derives it the same way (`ArchiveImporter.metadataSQL`).
            row.mcpServer = label(use.name.flatMap(mcpServer))
            row.callerType = label(use.callerType)
            row.inputChars = use.inputChars
            out.toolUses.append(row)
        }
        return out
    }

    // MARK: - Messages

    private enum Kind { case user, assistant }

    private struct Header {
        var timestamp: String?
        var uuid: String?
        var sessionId: String?
        var agentId: String?
        var entrypoint: String?
        var promptSource: String?
        var turnOrigin: String?
        var scheduledTaskId: String?
        var wakeupSource: String?
        var requestId: String?
        var originKind: String?
        var isSidechain: Bool?
        var isMeta: Bool?
        var isCompactSummary: Bool?
    }

    private struct UserMessage {
        var textChars: Int64?
        var notification: Notification?
        var hasToolResult = false
        var results: [(toolUseId: String, chars: Int64?, isError: Bool?)] = []
    }

    private struct AssistantMessage {
        var messageId: String?
        var uses: [(id: String, name: String?, callerType: String?, inputChars: Int64?)] = []
    }

    /// `message` of a user record: `content` as a string, or as blocks.
    private static func userMessage(_ r: inout JSONBytes) -> UserMessage? {
        guard r.enterObject() else { r.skipValue(); return nil }
        var m = UserMessage()
        while let key = r.nextKey() {
            guard r.equals(key, "content") else { r.skipValue(); continue }
            switch r.peek() {
            case 0x22:
                guard let text = r.string(counting: true) else { return nil }
                m.textChars = text.scalars
                m.notification = notification(in: text, of: r)
            case 0x5B:
                _ = r.enterArray()
                var chars: Int64 = 0
                var firstText: JSONBytes.Token?
                while r.nextElement() {
                    let block = contentBlock(&r)
                    if block.isType("text", r), let text = block.text {
                        chars += text.scalars
                        if firstText == nil { firstText = text }
                    } else if block.isType("tool_result", r) {
                        m.hasToolResult = true
                        if let id = block.toolUseId {
                            m.results.append((id, block.contentScalars, block.isError))
                        }
                    }
                }
                m.textChars = chars
                m.notification = firstText.flatMap { notification(in: $0, of: r) }
            default:
                r.skipValue()
            }
        }
        return r.failed ? nil : m
    }

    /// `message` of an assistant record: its `id`, and the `tool_use` blocks
    /// of its content.
    private static func assistantMessage(_ r: inout JSONBytes) -> AssistantMessage? {
        guard r.enterObject() else { r.skipValue(); return nil }
        var m = AssistantMessage()
        while let key = r.nextKey() {
            if r.equals(key, "id") {
                m.messageId = r.text()
            } else if r.equals(key, "content"), r.peek() == 0x5B {
                _ = r.enterArray()
                while r.nextElement() {
                    let block = contentBlock(&r)
                    if block.isType("tool_use", r), let id = block.id {
                        m.uses.append((id, block.name, block.callerType, block.inputScalars))
                    }
                }
            } else {
                r.skipValue()
            }
        }
        return r.failed ? nil : m
    }

    /// One block of a message's content, of any type: what any type needs,
    /// read in one pass whatever order its keys come in.
    private struct Block {
        var type: JSONBytes.Token?
        var text: JSONBytes.Token?
        var id: String?
        var name: String?
        var toolUseId: String?
        var isError: Bool?
        var callerType: String?
        var inputScalars: Int64?
        var contentScalars: Int64?

        func isType(_ literal: StaticString, _ r: JSONBytes) -> Bool {
            type.map { r.equals($0, literal) } ?? false
        }
    }

    private static func contentBlock(_ r: inout JSONBytes) -> Block {
        var b = Block()
        guard r.enterObject() else { r.skipValue(); return b }
        while let key = r.nextKey() {
            switch key.byteCount {
            case 4 where r.equals(key, "type"): b.type = r.string()
            case 4 where r.equals(key, "text"): b.text = r.string(counting: true)
            case 2 where r.equals(key, "id"): b.id = r.text()
            case 4 where r.equals(key, "name"): b.name = r.text()
            case 11 where r.equals(key, "tool_use_id"): b.toolUseId = r.text()
            case 8 where r.equals(key, "is_error"): b.isError = r.bool()
            case 5 where r.equals(key, "input"): b.inputScalars = r.stringValueScalars()
            case 7 where r.equals(key, "content"): b.contentScalars = resultScalars(&r)
            case 6 where r.equals(key, "caller"): b.callerType = memberText(&r, "type")
            default:
                if key.escaped { b = escapedKey(key, &r, b) } else { r.skipValue() }
            }
        }
        return b
    }

    /// A block key written with an escape: the same keys, by their text.
    private static func escapedKey(_ key: JSONBytes.Token, _ r: inout JSONBytes, _ block: Block) -> Block {
        var b = block
        switch r.decode(key) {
        case "type": b.type = r.string()
        case "text": b.text = r.string(counting: true)
        case "id": b.id = r.text()
        case "name": b.name = r.text()
        case "tool_use_id": b.toolUseId = r.text()
        case "is_error": b.isError = r.bool()
        case "input": b.inputScalars = r.stringValueScalars()
        case "content": b.contentScalars = resultScalars(&r)
        case "caller": b.callerType = memberText(&r, "type")
        default: r.skipValue()
        }
        return b
    }

    /// A tool result's `content`: a string's characters, or the sum of its
    /// `text` blocks'; nil for anything else.
    private static func resultScalars(_ r: inout JSONBytes) -> Int64? {
        switch r.peek() {
        case 0x22:
            return r.string(counting: true)?.scalars
        case 0x5B:
            _ = r.enterArray()
            var total: Int64 = 0
            while r.nextElement() {
                let block = contentBlock(&r)
                if block.isType("text", r), let text = block.text { total += text.scalars }
            }
            return r.failed ? nil : total
        default:
            r.skipValue()
            return nil
        }
    }

    /// At an object: the text of its member `name`; nil (and the value
    /// skipped) otherwise.
    private static func memberText(_ r: inout JSONBytes, _ name: StaticString) -> String? {
        guard r.enterObject() else { r.skipValue(); return nil }
        var found: String?
        while let key = r.nextKey() {
            if r.equals(key, name) { found = label(r.text()) } else { r.skipValue() }
        }
        return found
    }

    private static func originKind(_ r: inout JSONBytes) -> String? {
        memberText(&r, "kind")
    }

    // MARK: - Top-level keys

    private enum TopKey {
        case type, message, timestamp, uuid, sessionId, agentId, entrypoint, promptSource,
             turnOrigin, scheduledTaskId, wakeupSource, requestId, isSidechain, isMeta,
             isCompactSummary, origin
    }

    private static let topKeys: [(StaticString, TopKey)] = [
        ("type", .type), ("message", .message), ("timestamp", .timestamp), ("uuid", .uuid),
        ("sessionId", .sessionId), ("agentId", .agentId), ("entrypoint", .entrypoint),
        ("promptSource", .promptSource), ("turnOrigin", .turnOrigin),
        ("scheduledTaskId", .scheduledTaskId), ("wakeupSource", .wakeupSource),
        ("requestId", .requestId), ("isSidechain", .isSidechain), ("isMeta", .isMeta),
        ("isCompactSummary", .isCompactSummary), ("origin", .origin),
    ]

    private static func topKey(_ r: JSONBytes, _ key: JSONBytes.Token) -> TopKey? {
        for (name, value) in topKeys where (key.escaped || key.byteCount == name.utf8CodeUnitCount)
            && r.equals(key, name) {
            return value
        }
        return nil
    }

    // MARK: - Notifications

    /// What a `<task-notification>` message says about itself, from its tags.
    struct Notification: Equatable {
        var kind: String
        var status: String?
        var taskId: String?
        var toolUseId: String?
    }

    /// The notification a message's first text is, or nil when it doesn't
    /// start with `<task-notification>`.
    ///
    /// Its kind, from Claude Code's own tags and wording (measured on a real
    /// tree: 13,420 background commands, 6,906 agents, 535 Monitor events and
    /// a few dozen others among 22k notifications):
    /// - `monitor`: it carries an `<event>` (a Monitor's or a watch's event);
    /// - `background_command`: its `<summary>` starts `Background command`;
    /// - `agent_finished`: its `<summary>` starts `Agent ` (an agent task that
    ///   ended, whatever its `<status>`);
    /// - `other`: anything else (a workflow, a new kind).
    ///
    /// The status, task id and tool use id are each the first such tag with
    /// no `<` inside, kept only when it is a short token (`isToken`), so no
    /// text can ride in on them. The summary and the event are read for the
    /// kind and dropped: the summary quotes the description the Monitor or
    /// command was given, which is the user's or the model's own text, and the
    /// event is the watched process's output.
    static func notification(in token: JSONBytes.Token, of r: JSONBytes) -> Notification? {
        guard r.hasPrefix(token, "<task-notification>") else { return nil }
        let bytes = Array(r.decode(token).utf8)
        let summary = firstTag("summary", in: bytes)
        let kind: String
        if find(Array("<event>".utf8), in: bytes, from: 0) != nil {
            kind = "monitor"
        } else if let summary, summary.hasPrefix("Background command") {
            kind = "background_command"
        } else if let summary, summary.hasPrefix("Agent ") {
            kind = "agent_finished"
        } else {
            kind = "other"
        }
        return Notification(
            kind: kind,
            status: firstTag("status", in: bytes).flatMap { isToken($0) ? $0 : nil },
            taskId: firstTag("task-id", in: bytes).flatMap { isToken($0) ? $0 : nil },
            toolUseId: firstTag("tool-use-id", in: bytes).flatMap { isToken($0) ? $0 : nil })
    }

    /// The inside of the first `<name>…</name>` with no `<` inside it: what
    /// the regular expression `<name>([^<]*)</name>` finds first.
    static func firstTag(_ name: String, in bytes: [UInt8]) -> String? {
        let open = Array("<\(name)>".utf8)
        let close = Array("</\(name)>".utf8)
        var from = 0
        while let at = find(open, in: bytes, from: from) {
            let inner = at + open.count
            var k = inner
            while k < bytes.count, bytes[k] != 0x3C { k += 1 }
            if bytes[k...].starts(with: close) {
                return String(decoding: bytes[inner..<k], as: UTF8.self)
            }
            from = at + 1
        }
        return nil
    }

    private static func find(_ needle: [UInt8], in bytes: [UInt8], from: Int) -> Int? {
        guard !needle.isEmpty, bytes.count >= needle.count else { return nil }
        var k = from
        while k + needle.count <= bytes.count {
            if bytes[k] == needle[0], bytes[k..<(k + needle.count)].elementsEqual(needle) { return k }
            k += 1
        }
        return nil
    }

    /// The longest a free-form label is kept: an entrypoint, a prompt source,
    /// a tool, MCP server or agent type name. They are short enums and names in
    /// practice; a cap keeps a long or hostile value from riding into the
    /// archive. Counted in Unicode scalars, as DuckDB's `substr` counts
    /// characters; `ArchiveImporter.metadataSQL` and `AgentMetaReader` apply the
    /// same cap, and `ArchiveMetadataTests` holds them together.
    public static let maxLabelScalars = 64

    static func label(_ s: String?) -> String? {
        guard let s else { return nil }
        let scalars = s.unicodeScalars
        guard scalars.count > maxLabelScalars else { return s }
        var out = String.UnicodeScalarView()
        out.append(contentsOf: scalars.prefix(maxLabelScalars))
        return String(out)
    }

    /// 1 to 64 of `A-Z a-z 0-9 _ -`: an id or a status, never a sentence.
    static func isToken(_ s: String) -> Bool {
        let u = s.utf8
        guard (1...64).contains(u.count) else { return false }
        return u.allSatisfy { c in
            (0x30...0x39).contains(c) || (0x41...0x5A).contains(c) || (0x61...0x7A).contains(c)
                || c == 0x5F || c == 0x2D
        }
    }

    /// `8-4-4-4-12` hex digits, either case.
    static func isCanonicalUUID(_ s: String) -> Bool {
        let u = Array(s.utf8)
        guard u.count == 36 else { return false }
        for (k, c) in u.enumerated() {
            if k == 8 || k == 13 || k == 18 || k == 23 {
                guard c == 0x2D else { return false }
            } else {
                guard (0x30...0x39).contains(c) || (0x41...0x46).contains(c) || (0x61...0x66).contains(c)
                else { return false }
            }
        }
        return true
    }

    /// `<server>` of a tool named `mcp__<server>__<tool>`: up to the first
    /// `__` after the prefix, never empty.
    static func mcpServer(_ name: String) -> String? {
        let u = Array(name.utf8)
        let prefix = Array("mcp__".utf8)
        guard u.count > prefix.count, u.starts(with: prefix) else { return nil }
        var k = prefix.count
        while k + 1 < u.count {
            if u[k] == 0x5F, u[k + 1] == 0x5F {
                guard k > prefix.count else { return nil }
                return String(decoding: u[prefix.count..<k], as: UTF8.self)
            }
            k += 1
        }
        return nil
    }
}
