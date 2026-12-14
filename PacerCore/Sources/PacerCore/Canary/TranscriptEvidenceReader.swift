import Foundation

/// Reads one session's transcripts for what the data canary needs from them
/// (`SessionTotalsCanary.TranscriptEvidence`): the requests Claude Code logged
/// and answered, the lines that mark its untranscribed calls, and the counters
/// it saved into the session's own transcript.
///
/// Deliberately not the ingest parser: the canary checks the parser, so it
/// reads the lines its own way. Claude Code writes compact JSON, so each line
/// is first searched for a few fixed byte strings and only the few that hold
/// one are decoded: a request (`"type":"api-request"`), a usage line that
/// names its request (`"requestRef":"`), a recap or a compaction
/// (`"subtype":"…"`), a WebSearch result (`"searchCount":`), the saved
/// counters (`"type":"cost-state"`), a Claude Desktop session
/// (`"entrypoint":"claude-desktop"`). The byte strings only choose what to
/// decode; what a line is comes from its own top-level fields. Text inside a
/// message is escaped and can't match, but a tool's input is an object whose
/// keys appear unescaped: a usage line whose tool input holds
/// `"type":"cost-state"` is still a usage line. Streams line by line
/// (correctness rule 3); a line that does not decode is skipped (rule 6).
public enum TranscriptEvidenceReader {

    /// A line that marks a call Claude Code made off the record, with when.
    public struct Marker: Sendable, Equatable {
        public enum Kind: Sendable, Equatable { case compaction, recap, webSearch }
        public let kind: Kind
        public let at: Date?
        /// Searches the line reports (`searchCount`); 1 for the others.
        public let count: Int
    }

    /// One answered request's tokens, as its usage lines carry them.
    public struct Tokens: Sendable, Equatable {
        public var input: Int64 = 0
        public var output: Int64 = 0
        public var cacheRead: Int64 = 0
        /// 5-minute plus 1-hour writes, read as Pacer reads them: the split
        /// when the line has one, else the summed field.
        public var cacheWrite: Int64 = 0

        public init(input: Int64 = 0, output: Int64 = 0, cacheRead: Int64 = 0, cacheWrite: Int64 = 0) {
            self.input = input
            self.output = output
            self.cacheRead = cacheRead
            self.cacheWrite = cacheWrite
        }

        /// Each kind the larger of the two copies'.
        func atLeast(_ other: Tokens) -> Tokens {
            Tokens(input: max(input, other.input), output: max(output, other.output),
                   cacheRead: max(cacheRead, other.cacheRead),
                   cacheWrite: max(cacheWrite, other.cacheWrite))
        }

        /// Saturating: a corrupt usage line must not trap Pacer.
        static func + (a: Tokens, b: Tokens) -> Tokens {
            Tokens(input: a.input.saturatingAdd(b.input), output: a.output.saturatingAdd(b.output),
                   cacheRead: a.cacheRead.saturatingAdd(b.cacheRead),
                   cacheWrite: a.cacheWrite.saturatingAdd(b.cacheWrite))
        }
    }

    /// What one pass found, before the store is asked about the requests.
    public struct Scan: Sendable, Equatable {
        /// Dedup key (`message.id:requestId`) of each answered request's usage
        /// line, by request. A request answered only by `<synthetic>` lines
        /// (an error) is not here: Pacer drops those by rule.
        public var answered: [String: String] = [:]
        /// When each answered request's first usage line was written.
        public var answeredAt: [String: Date] = [:]
        /// Each answered request's tokens, each kind the most any copy of its
        /// usage line carries: output grows while Claude Code streams the
        /// message and only the finished copy holds all of it (rule 7); the
        /// other kinds are the same on every copy.
        public var tokensByRequest: [String: Tokens] = [:]
        /// Request ids Claude Code logged for this session.
        public var logged: Set<String> = []
        /// Markers counted inside the window `read` was given.
        public var compactions = 0
        public var recaps = 0
        public var webSearches = 0
        /// Every marker read, for counting in another window (`markers(in:)`).
        public var markers: [Marker] = []
        public var desktop = false
        /// A `derived-from` line names a session other than this one: a fork,
        /// whose saved counters start from its parent's (#509).
        public var derived = false
        /// The counters of the session's last `cost-state` line: what Claude
        /// Code saved at its latest clean exit (`ClaudeSessionTotals`), saved
        /// at the newest line of its main transcript before it. A session
        /// resumed from another directory has a main transcript in each
        /// project folder; the latest save among them wins.
        public var counters: ClaudeSessionTotals?
        /// A main transcript answers a request after those counters were
        /// saved: the session went on, and they do not hold what followed.
        public var turnsAfterCounters = false
        /// The newest timestamp read so far in the main transcript being read.
        var mainNewest: Date?
        /// The newest answered request in any main transcript.
        var mainLatestAnswer: Date?
        /// Which of `read`'s parts is being read, and which one the counters
        /// came from.
        var part = 0
        var countersPart: Int?

        public init() {}

        /// Logged requests no usage line answers.
        public var unanswered: Int { logged.subtracting(answered.keys).count }

        /// The answered requests' dedup keys, each once.
        public var answeredKeys: Set<String> { Set(answered.values) }

        /// The dedup keys of requests answered at or after `since`; a usage
        /// line with no readable time is kept.
        public func answeredKeys(since: Date?) -> Set<String> {
            guard let since else { return answeredKeys }
            var keys = Set<String>()
            for (ref, key) in answered where (answeredAt[ref].map { $0 >= since } ?? true) {
                keys.insert(key)
            }
            return keys
        }

        mutating func noteMain(_ at: Date?) {
            guard let at else { return }
            if mainNewest.map({ at > $0 }) ?? true { mainNewest = at }
        }

        /// The transcripts' own tokens: each answered request once.
        public var transcribed: Tokens { tokensByRequest.values.reduce(Tokens(), +) }

        /// The transcripts' own output: each answered request once.
        public var transcribedOutput: Int64 { transcribed.output }

        /// Markers inside `window` (all when nil): compactions, recaps, and
        /// web searches summed over their lines' `searchCount`.
        public func markers(in window: ClosedRange<Date>?)
            -> (compactions: Int, recaps: Int, webSearches: Int) {
            var counts = (compactions: 0, recaps: 0, webSearches: 0)
            for marker in markers {
                if let window {
                    guard let at = marker.at, window.contains(at) else { continue }
                }
                // Saturating: `searchCount` is the transcript's number.
                switch marker.kind {
                case .compaction: counts.compactions = counts.compactions.saturatingAdd(marker.count)
                case .recap: counts.recaps = counts.recaps.saturatingAdd(marker.count)
                case .webSearch: counts.webSearches = counts.webSearches.saturatingAdd(marker.count)
                }
            }
            return counts
        }
    }

    private struct Line: Decodable {
        let type: String?
        let subtype: String?
        let id: String?
        let sessionId: String?
        let timestamp: String?
        let requestRef: String?
        let requestId: String?
        let entrypoint: String?
        let message: Message?
        /// `derived-from` lines only: the sessions this one came from, and
        /// itself. Field names only; nothing of their content is read.
        let sessions: [Origin]?

        struct Origin: Decodable { let id: String?, via: String? }

        struct Message: Decodable {
            let id: String?
            let model: String?
            let usage: Usage?
        }

        struct Usage: Decodable {
            let output_tokens: Int64?
            let input_tokens: Int64?
            let cache_read_input_tokens: Int64?
            let cache_creation_input_tokens: Int64?
            let cache_creation: CacheCreation?

            struct CacheCreation: Decodable {
                let ephemeral_5m_input_tokens: Int64?
                let ephemeral_1h_input_tokens: Int64?
            }

            enum CodingKeys: String, CodingKey {
                case output_tokens, input_tokens, cache_read_input_tokens,
                     cache_creation_input_tokens, cache_creation
            }

            /// `output_tokens` decodes as it always has (a bad one fails the
            /// line), so which lines answer a request is unchanged. The other
            /// kinds feed only `countersSkip` and are read leniently: a shape
            /// not expected counts as none.
            init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                output_tokens = try c.decodeIfPresent(Int64.self, forKey: .output_tokens)
                input_tokens = (try? c.decodeIfPresent(Int64.self, forKey: .input_tokens)) ?? nil
                cache_read_input_tokens =
                    (try? c.decodeIfPresent(Int64.self, forKey: .cache_read_input_tokens)) ?? nil
                cache_creation_input_tokens =
                    (try? c.decodeIfPresent(Int64.self, forKey: .cache_creation_input_tokens)) ?? nil
                cache_creation = (try? c.decodeIfPresent(CacheCreation.self, forKey: .cache_creation)) ?? nil
            }

            /// As `JSONLParser` splits it: the explicit tiers when either is
            /// set, else the summed field (older lines).
            var tokens: Tokens {
                let fiveMinute = cache_creation?.ephemeral_5m_input_tokens ?? 0
                let oneHour = cache_creation?.ephemeral_1h_input_tokens ?? 0
                let summed = cache_creation_input_tokens ?? 0
                let write = fiveMinute == 0 && oneHour == 0 && summed > 0
                    ? summed : fiveMinute.saturatingAdd(oneHour)
                return Tokens(input: input_tokens ?? 0, output: output_tokens ?? 0,
                              cacheRead: cache_read_input_tokens ?? 0, cacheWrite: write)
            }
        }
    }

    /// A WebSearch tool's result line: only its time and the searches the
    /// side request ran (#555). `toolUseResult` is a string on other tools'
    /// lines, which then do not decode here.
    private struct SearchLine: Decodable {
        let timestamp: String?
        let toolUseResult: Result?

        struct Result: Decodable { let searchCount: Int? }
    }

    /// Any line's own `entrypoint`, and nothing else of it.
    private struct EntryPointLine: Decodable { let entrypoint: String? }

    private static let decoder = JSONDecoder()
    private static let requestNeedle = Data(#""type":"api-request""#.utf8)
    private static let answerNeedle = Data(#""requestRef":""#.utf8)
    private static let subtypeNeedle = Data(#""subtype":""#.utf8)
    private static let derivedNeedle = Data(#""type":"derived-from""#.utf8)
    private static let desktopNeedle = Data(#""entrypoint":"claude-desktop""#.utf8)
    private static let searchNeedle = Data(#""searchCount":"#.utf8)
    private static let countersNeedle = Data(#""type":"cost-state""#.utf8)

    /// One transcript and how much of it to read.
    public struct Part: Sendable, Equatable {
        public let url: URL
        /// Bytes to read from the start: the size the canary checked Pacer's
        /// cursor against. A session resumed since then has more, which Pacer
        /// may not have read yet; reading it would report Pacer's lag as a
        /// loss. nil reads to the end.
        public let upTo: Int64?

        public init(url: URL, upTo: Int64? = nil) {
            self.url = url
            self.upTo = upTo
        }
    }

    /// Read `parts`, the transcripts of `sessionId`. Markers are counted
    /// inside `window` (the counters' span; all when nil) and kept for
    /// `Scan.markers(in:)`; requests count over the whole session.
    public static func read(
        _ parts: [Part], sessionId: String, window: ClosedRange<Date>?
    ) -> Scan {
        var scan = Scan()
        for (index, part) in parts.enumerated() {
            // Lineage and saved counters are the session's own: a subagent
            // file's `derived-from` must not mark its parent.
            let main = part.url.lastPathComponent == "\(sessionId).jsonl"
            scan.part = index
            scan.mainNewest = nil
            forEachLine(of: part.url, upTo: part.upTo) { line in
                take(line, sessionId: sessionId, main: main, into: &scan)
            }
        }
        // Across main transcripts, by time: a turn in another folder's copy
        // after the counters were saved.
        if let saved = scan.counters?.savedAt, let answered = scan.mainLatestAnswer, answered > saved {
            scan.turnsAfterCounters = true
        }
        let counts = scan.markers(in: window)
        scan.compactions = counts.compactions
        scan.recaps = counts.recaps
        scan.webSearches = counts.webSearches
        return scan
    }

    /// `read` of whole files.
    public static func read(
        files: [URL], sessionId: String, window: ClosedRange<Date>?
    ) -> Scan {
        read(files.map { Part(url: $0) }, sessionId: sessionId, window: window)
    }

    static func take(_ line: Data, sessionId: String, main: Bool = true, into scan: inout Scan) {
        // Each marker by the line's own fields (the type's comment): a line
        // that only holds the bytes somewhere inside goes on to the checks
        // below, where a usage line is read as one.
        if !scan.desktop, line.range(of: desktopNeedle) != nil,
           (try? decoder.decode(EntryPointLine.self, from: line))?.entrypoint == "claude-desktop" {
            scan.desktop = true
        }
        if line.range(of: countersNeedle) != nil,
           let fields = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
           fields["type"] as? String == "cost-state" {
            if main { takeCounters(fields, sessionId: sessionId, into: &scan) }
            return
        }
        if line.range(of: searchNeedle) != nil,
           let search = try? decoder.decode(SearchLine.self, from: line),
           let count = search.toolUseResult?.searchCount {
            if count > 0 {
                let at = search.timestamp.flatMap(JSONLLineParser.parseTimestampForImport)
                scan.markers.append(Marker(kind: .webSearch, at: at, count: count))
                if main { scan.noteMain(at) }
            }
            return
        }
        guard line.range(of: answerNeedle) != nil
                || line.range(of: derivedNeedle) != nil
                || line.range(of: requestNeedle) != nil
                || line.range(of: subtypeNeedle) != nil,
              let raw = try? decoder.decode(Line.self, from: line)
        else { return }
        let at = raw.timestamp.flatMap(JSONLLineParser.parseTimestampForImport)
        if main { scan.noteMain(at) }
        switch raw.type {
        case "assistant":
            guard let ref = raw.requestRef,
                  let model = raw.message?.model, !model.isEmpty,
                  model != JSONLLineParser.syntheticModelSentinel,
                  let messageId = raw.message?.id, let requestId = raw.requestId
            else { return }
            if scan.answered[ref] == nil {
                scan.answered[ref] = "\(messageId):\(requestId)"
                scan.answeredAt[ref] = at
            }
            let copy = raw.message?.usage?.tokens ?? Tokens()
            scan.tokensByRequest[ref] = scan.tokensByRequest[ref].map { $0.atLeast(copy) } ?? copy
            if main {
                if let at, scan.mainLatestAnswer.map({ at > $0 }) ?? true { scan.mainLatestAnswer = at }
                // In the file the counters came from, by position.
                if scan.countersPart == scan.part { scan.turnsAfterCounters = true }
            }
        case "api-request":
            // A resume can carry another session's log lines into this file.
            guard let id = raw.id, raw.sessionId == nil || raw.sessionId == sessionId else { return }
            scan.logged.insert(id)
        case "derived-from":
            // Only a fork inherits its parent's counters. On one real Mac's
            // `derived-from` entries, by `via` (naming its own id / another):
            //   resume 27 / 22, compact 35 / 21, fork 0 / 42,
            //   subprocess 0 / 37, launch (type unknown) 0 / 14,
            // and every session measured inflated (1.15x-10.8x) had a `fork`
            // entry. A resume or compaction naming a prior id must keep its
            // token check: an under-count there has to stay visible.
            guard main else { return }
            if raw.sessions?.contains(where: {
                $0.via == "fork" && $0.id.map { !$0.isEmpty && $0 != sessionId } ?? false
            }) == true {
                scan.derived = true
            }
        case "system":
            switch raw.subtype {
            case "compact_boundary": scan.markers.append(Marker(kind: .compaction, at: at, count: 1))
            case "away_summary": scan.markers.append(Marker(kind: .recap, at: at, count: 1))
            default: return
            }
        default:
            return
        }
    }

    /// A `cost-state` line of the main transcript: Claude Code's counters for
    /// the session as its process exited. The latest save wins; its line carries
    /// no time, so it is placed at the newest line before it.
    private static func takeCounters(_ fields: [String: Any], sessionId: String, into scan: inout Scan) {
        guard (fields["sessionId"] as? String).map({ $0 == sessionId }) ?? true,
              let counters = ClaudeSessionTotals(costState: fields, sessionId: sessionId,
                                                 savedAt: scan.mainNewest)
        else { return }
        // Another folder's copy may hold a later save.
        if let held = scan.counters,
           (held.savedAt ?? .distantPast) > (counters.savedAt ?? .distantPast) { return }
        scan.counters = counters
        scan.countersPart = scan.part
        scan.turnsAfterCounters = false
    }

    /// The longest line handed on. Every line the canary decodes is small (a
    /// request log entry, a marker, a usage line); an assistant line can carry
    /// megabytes of tool input, and a line that never ends would otherwise
    /// grow the buffer without bound. Longer lines are skipped whole: a usage
    /// line lost that way only makes the request check see fewer requests.
    static let maxLineBytes = 64 << 20

    /// Every complete line of `url` within its first `upTo` bytes, a chunk at
    /// a time. A trailing line with no newline is still being written and is
    /// left out, as the scanner leaves it. Each byte is searched for a newline
    /// once, however many chunks a line spans.
    static func forEachLine(of url: URL, upTo limit: Int64? = nil,
                            maxLineBytes: Int = maxLineBytes, chunkBytes: Int = 1 << 20,
                            _ body: (Data) -> Void) {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return }
        defer { try? handle.close() }
        var remaining = limit ?? .max
        var pending = Data()
        var searched = 0          // bytes of `pending` already searched
        var skipping = false      // inside a line longer than `maxLineBytes`
        // A pool per chunk, as `JSONLScanner` does: reads come back
        // autoreleased and nothing else drains them during one long pass.
        while remaining > 0, autoreleasepool(invoking: { () -> Bool in
            let want = Int(min(Int64(chunkBytes), remaining))
            guard let chunk = try? handle.read(upToCount: want), !chunk.isEmpty else {
                return false
            }
            remaining -= Int64(chunk.count)
            pending.append(chunk)
            var start = pending.startIndex
            var from = pending.index(pending.startIndex, offsetBy: searched)
            while let newline = pending[from...].firstIndex(of: 0x0A) {
                if skipping {
                    skipping = false
                } else if newline > start {
                    body(Data(pending[start..<newline]))
                }
                start = pending.index(after: newline)
                from = start
            }
            pending.removeSubrange(pending.startIndex..<start)
            searched = pending.count
            if pending.count > maxLineBytes {
                pending = Data()
                searched = 0
                skipping = true
            }
            return true
        }) {}
    }
}
