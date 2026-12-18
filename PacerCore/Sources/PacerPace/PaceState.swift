import Foundation

/// The verdict file `gate` writes and `status` reads, in `~/.claude/pace/`:
/// `state-<run>.json` when a run names itself (`PACE_RUN`), else
/// `state-session-<first 8 of CLAUDE_CODE_SESSION_ID>.json` in a Claude Code
/// session (#265), else `state.json`. `PACE_STATE` or `--state` names any
/// other path.
///
/// The format is the bash `pace.sh`'s, byte for byte: a verdict written by the
/// script before an update must still read after it, and the skill's SKILL.md
/// documents the directory. Fields are read back the way `pace.sh` read them (the value
/// between the 3rd and 4th quote on the line naming the key), not by a JSON
/// decoder: a file someone edited by hand, or one cut short, still answers
/// what it can.
///
/// **One verdict per model (#530).** An orchestrator whose fan-out runs two
/// models gates once for each, in one session's file. The file kept one
/// verdict, so the second gate took the first's away: Sonnet subagents read
/// "last gate was for opus". So after the latest verdict, written as it
/// always was, comes `"verdicts"`: each gated model's own verdict (keyed by
/// `slotKey`), with every field and its own `updatedAt`, so each expires on
/// its own clock. The latest verdict stays first and whole because a reader
/// takes the first line naming a key: a `pacer` from before this reads the
/// latest verdict exactly as before (a Sonnet reader after an Opus gate gets
/// the refusal it always got), and a file such a `pacer` writes has no
/// `"verdicts"`, which a reader here answers from the latest verdict alone.
struct PaceStateFile {
    let path: String
    /// One model's verdict's lines, when this reads that verdict rather than
    /// the file's latest (`verdict(for:)`). Read once: a view of the file as
    /// it was, where `self` re-reads the file on every field.
    private let slotText: String?

    init(path: String) {
        self.path = path
        slotText = nil
    }

    private init(path: String, slotText: String) {
        self.path = path
        self.slotText = slotText
    }

    struct Verdict {
        let status: String
        let tripWindow: String
        let model: String
        let cap: PaceRules.Cap
        /// The gate's `--eta` horizon in seconds (0 = none) and `--window`,
        /// so a later `wait` judges by the same rules (#258).
        var eta: Int = 0
        var window: String = "all"
        /// The model was resolved from `auto` (#264): a later `wait` resolves
        /// it again instead of keeping what the session ran then.
        var modelAuto = false
        /// Points below the safe limit the gate stopped at (#263).
        var margin = 0
        /// The gate's `--resume-headroom` (nil: `auto`), so a bare `wait`
        /// resumes onto a switched-to login by the same rule (#313).
        var resumeHeadroom: Int?
        let usedPercent: String?
        let resetsIn: String?
        let note: String
        /// For a pause: the window that tripped, on which account, at what
        /// limit, so a `wait` holds that one window until it clears (#267).
        var tripIdentity = ""
        var tripAccount = ""
        var tripLimit: Double?
        /// For a GO: when it stops describing the windows it was judged on,
        /// the soonest binding window's projected arrival at its limit,
        /// within the shelf life (#313). `status` re-gates it after.
        var goUntil: Date?
        /// The account(s) whose windows were judged, comma-separated (#343).
        var account = ""
        /// The `--account` (or `PACE_ACCOUNT`) it was gated with, if any, so
        /// a refresh re-gates that account rather than the session's.
        var accountFlag = ""
        /// The default login when it was written, per `DefaultLoginMarker`
        /// (empty when there was none to read), and whether the account it
        /// judged moves with that login. A verdict that does is stale once
        /// the login names another account (#343).
        var login = ""
        var followsLogin = true
        /// For a pause: whether a login switch can end it (`PaceSwitchOutlook`:
        /// `expected`, `later`, `possible`, `none`), so a gate-only `status`
        /// can say what to wait for without a percentage.
        var switchOutlook = ""

        /// Which of the file's verdicts this one is (#530).
        var slotKey: String { PaceStateFile.slotKey(model: model, auto: modelAuto, accountFlag: accountFlag) }

        /// Its members, one per line at `indent`, without commas.
        func members(now: Date, indent: String) -> [String] {
            let cap: String
            switch self.cap {
            case .safe: cap = "\"safe\""
            case .value(let text): cap = text
            }
            return [
                "\"status\": \"\(status)\"",
                "\"tripWindow\": \"\(tripWindow)\"",
                "\"model\": \"\(model)\"",
                "\"cap\": \(cap)",
                "\"eta\": \(eta)",
                "\"window\": \"\(window)\"",
                "\"autoModel\": \(modelAuto)",
                "\"margin\": \(margin)",
                "\"resumeHeadroom\": \(resumeHeadroom.map(String.init) ?? "\"auto\"")",
                "\"usedPercent\": \(usedPercent ?? "null")",
                "\"resetsInSeconds\": \(resetsIn ?? "null")",
                "\"tripIdentity\": \"\(tripIdentity)\"",
                "\"tripAccount\": \"\(tripAccount)\"",
                "\"tripLimit\": \(tripLimit.map(PaceFormat.awkNumber) ?? "null")",
                "\"goUntil\": \(goUntil.map { "\"\(PaceFormat.utcStamp($0))\"" } ?? "null")",
                "\"account\": \"\(account)\"",
                "\"accountFlag\": \"\(accountFlag)\"",
                "\"login\": \"\(login)\"",
                "\"followsLogin\": \(followsLogin)",
                "\"switch\": \"\(switchOutlook)\"",
                "\"note\": \"\(note)\"",
                "\"updatedAt\": \"\(PaceFormat.utcStamp(now))\"",
            ].map { indent + $0 }
        }
    }

    /// The key a verdict is kept under, and a caller looks one up by: the
    /// model it was gated for (`auto` for one resolved from `auto`, which a
    /// later `wait` or refresh resolves again), and an `--account` it was told
    /// outright. Margins are not part of it: a reader asking for another
    /// margin is refused, as it was.
    static func slotKey(model: String, auto: Bool, accountFlag: String) -> String {
        let base = auto ? "auto" : model
        let key = accountFlag.isEmpty ? base : "\(base)@\(accountFlag)"
        // A JSON key, and found again by its line: nothing that would end it.
        return String(String.UnicodeScalarView(key.unicodeScalars.filter {
            $0 != "\"" && $0 != "\\" && $0.value >= 0x20
        }))
    }

    /// How long another model's verdict is kept once nothing re-gates it. A
    /// verdict is stale long before; this only bounds the file of a named run
    /// (never pruned) that gated many models over months.
    static let verdictLifetime = sessionFileLifetime

    /// Written to a temporary file and renamed into place, so a reader never
    /// sees half a verdict: the latest verdict as it always was, then every
    /// model's (#530), this one replacing its own. `lockHeld` says the caller
    /// already holds the lock beside the file (a refreshing `status`);
    /// otherwise the write takes it briefly, so two writers merging other
    /// models' verdicts at once do not drop one.
    func write(_ v: Verdict, now: Date, lockHeld: Bool = false) {
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let lock = lockHeld ? nil : PaceRefreshLock(path: lockPath)
        // Brief: other holders are writers (milliseconds) or a refresh
        // (seconds). Past that, write unlocked rather than not at all.
        var tries = 0
        while let lock, lock.acquire() == .held, tries < Self.writeLockTries {
            usleep(20_000)
            tries += 1
        }
        defer { lock?.release() }

        let existing = (try? String(contentsOfFile: path, encoding: .utf8)) ?? ""
        var slots = Self.slots(in: existing)
        // The latest verdict is always one of the file's verdicts too, except
        // in a file an older `pacer` wrote: keep that one as its own, so a
        // gate for another model does not take it away.
        if let latest = Self.latestMembers(in: existing) {
            let view = PaceStateFile(path: path, slotText: latest.joined(separator: "\n"))
            let key = Self.slotKey(model: view.quoted("model") ?? "", auto: view.bare("autoModel") == "true",
                                   accountFlag: view.quoted("accountFlag") ?? "")
            if !slots.contains(where: { $0.key == key }) { slots.insert((key, latest), at: 0) }
        }
        slots = slots
            .filter { slot in
                guard slot.key != v.slotKey else { return true }
                guard let age = PaceStateFile(path: path, slotText: slot.lines.joined(separator: "\n"))
                    .age(now: now) else { return true }
                return TimeInterval(age) <= Self.verdictLifetime
            }
        let mine = v.members(now: now, indent: "      ")
        if let index = slots.firstIndex(where: { $0.key == v.slotKey }) {
            slots[index].lines = mine
        } else {
            slots.append((v.slotKey, mine))
        }
        var body = "{\n" + v.members(now: now, indent: "  ").joined(separator: ",\n") + ",\n"
        body += "  \"verdicts\": {\n"
        body += slots.map { "    \"\($0.key)\": {\n" + $0.lines.joined(separator: ",\n") + "\n    }" }
            .joined(separator: ",\n")
        body += "\n  }\n}\n"
        let tmp = "\(path).tmp.\(ProcessInfo.processInfo.processIdentifier)"
        guard (try? body.write(toFile: tmp, atomically: false, encoding: .utf8)) != nil else { return }
        // rename(2), like `mv`: replaces the old file in one step.
        if rename(tmp, path) != 0 { try? FileManager.default.removeItem(atPath: tmp) }
    }

    /// 20 ms apart: about a second.
    static let writeLockTries = 50

    /// The section's opening line; everything before it is the latest verdict.
    private static let verdictsOpening = "  \"verdicts\": {"

    /// The per-model verdicts in `text`, in file order: each key and its
    /// member lines without their commas. A section cut short keeps what it
    /// has; a file without one (older `pacer`, or none) has none.
    static func slots(in text: String) -> [(key: String, lines: [String])] {
        var out: [(key: String, lines: [String])] = []
        var inside = false
        var open: (key: String, lines: [String])?
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            if !inside {
                inside = line.hasPrefix(verdictsOpening)
                continue
            }
            if var slot = open {
                if line.hasPrefix("    }") {
                    out.append(slot)
                    open = nil
                } else {
                    slot.lines.append(String(line.hasSuffix(",") ? line.dropLast() : line))
                    open = slot
                }
            } else if line.hasPrefix("    \""), line.hasSuffix("\": {") {
                open = (String(line.dropFirst(5).dropLast(4)), [])
            } else if line.hasPrefix("  }") {
                break
            }
        }
        if let open { out.append(open) }
        return out
    }

    /// The latest verdict's member lines in `text`, indented as a per-model
    /// verdict's and without their commas; nil when it has none.
    static func latestMembers(in text: String) -> [String]? {
        var out: [String] = []
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            if line.hasPrefix(verdictsOpening) { break }
            guard line.hasPrefix("  \"") else { continue }
            out.append("    " + (line.hasSuffix(",") ? line.dropLast() : line))
        }
        return out.contains { $0.contains("\"status\"") } ? out : nil
    }

    /// The verdict gated under `key` (#530), read as this reads the latest;
    /// nil when the file keeps none for it.
    func verdict(for key: String) -> PaceStateFile? {
        guard slotText == nil, let text = try? String(contentsOfFile: path, encoding: .utf8),
              let slot = Self.slots(in: text).last(where: { $0.key == key }) else { return nil }
        return PaceStateFile(path: path, slotText: slot.lines.joined(separator: "\n"))
    }

    /// Every verdict the file keeps per model (#530), with its key, in file order.
    func keptVerdicts() -> [(key: String, verdict: PaceStateFile)] {
        guard slotText == nil, let text = try? String(contentsOfFile: path, encoding: .utf8) else { return [] }
        return Self.slots(in: text).map { slot in
            (slot.key, PaceStateFile(path: path, slotText: slot.lines.joined(separator: "\n")))
        }
    }

    var exists: Bool { slotText != nil || FileManager.default.fileExists(atPath: path) }

    /// The part of a session id a default state file is named by: its first
    /// 8 characters, and only ones safe in a file name. Nil without an id.
    static func sessionTag(_ id: String?) -> String? {
        guard let id else { return nil }
        let safe = id.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }
        return safe.isEmpty ? nil : String(safe.prefix(8))
    }

    /// The lock a refreshing `status` holds beside this file (#266).
    var lockPath: String { path + ".lock" }

    /// The per-session files 0.9.19's opt-in tool gate wrote (removed in
    /// 0.9.20): `tool-gate-session-<tag>.json` and `.cache`. Kept here only so
    /// a Mac that turned it on has the leftovers pruned like any session file.
    static let toolGatePrefix = "tool-gate-session-"

    /// `<name>.cache.<pid>`: that hook wrote its cache under its own pid and
    /// renamed it into place, so this was left only when it stopped between.
    static func isCacheTemporary(_ name: String) -> Bool {
        guard let range = name.range(of: ".cache.", options: .backwards) else { return false }
        let pid = name[range.upperBound...]
        return !pid.isEmpty && pid.allSatisfy(\.isASCII) && pid.allSatisfy(\.isNumber)
    }

    /// How long another session's default verdict is kept. Any verdict is
    /// stale after `--max-age` (15 minutes by default), so a week is only
    /// about not deleting the file of a session that is still around.
    static let sessionFileLifetime: TimeInterval = 7 * 86_400

    /// Remove other sessions' default state files (and their refresh locks)
    /// untouched for `sessionFileLifetime`. One file per Claude Code session
    /// would otherwise accumulate for ever. Only `state-session-*` files:
    /// named runs and `state.json` are somebody's choice and stay.
    static func pruneSessionFiles(beside path: String, now: Date) {
        let dir = (path as NSString).deletingLastPathComponent
        let fm = FileManager.default
        guard let names = try? fm.contentsOfDirectory(atPath: dir) else { return }
        // A session's `pacer mode` choice goes with it, and so do the files
        // 0.9.19's tool gate left (its verdict, cache and a cache's temporary
        // copy).
        for name in names where ((name.hasPrefix("state-session-") || name.hasPrefix("mode-session-"))
            && name.hasSuffix(".json"))
            || (name.hasPrefix(Self.toolGatePrefix)
                && (name.hasSuffix(".json") || name.hasSuffix(".cache") || Self.isCacheTemporary(name))) {
            let file = (dir as NSString).appendingPathComponent(name)
            guard file != path,
                  let modified = (try? fm.attributesOfItem(atPath: file))?[.modificationDate] as? Date,
                  now.timeIntervalSince(modified) > sessionFileLifetime else { continue }
            try? fm.removeItem(atPath: file)
            try? fm.removeItem(atPath: file + ".lock")
        }
    }

    /// What a field is read from: one model's verdict, or the file up to its
    /// per-model verdicts, so the latest verdict never answers with another
    /// model's field.
    private var text: String? {
        if let slotText { return slotText }
        guard let whole = try? String(contentsOfFile: path, encoding: .utf8) else { return nil }
        guard let section = whole.range(of: "\n" + Self.verdictsOpening) else { return whole }
        return String(whole[..<section.lowerBound])
    }

    /// awk -F'"' '/"key"/ { print $4; exit }'
    func quoted(_ key: String) -> String? {
        guard let text else { return nil }
        for line in text.split(separator: "\n", omittingEmptySubsequences: false)
        where line.contains("\"\(key)\"") {
            let fields = line.split(separator: "\"", omittingEmptySubsequences: false)
            return fields.count >= 4 ? String(fields[3]) : ""
        }
        return nil
    }

    /// awk -F': ' '/"key"/ { gsub(/[ ,]/, "", $2); print $2; exit }'
    func bare(_ key: String) -> String? {
        guard let text else { return nil }
        for line in text.split(separator: "\n", omittingEmptySubsequences: false)
        where line.contains("\"\(key)\"") {
            let parts = line.components(separatedBy: ": ")
            guard parts.count >= 2 else { return "" }
            return parts[1].filter { $0 != " " && $0 != "," }
        }
        return nil
    }

    /// Seconds since the verdict was written, from its own `updatedAt` (a copy
    /// keeps that; it does not keep the mtime). Nil when it cannot be read,
    /// which skips the staleness check rather than failing it.
    func age(now: Date) -> Int? {
        guard let stamp = quoted("updatedAt"), !stamp.isEmpty,
              let written = PaceFormat.isoFormatter.date(from: stamp) else { return nil }
        return Int(floor(now.timeIntervalSince1970)) - Int(written.timeIntervalSince1970)
    }

    /// Whether the verdict is about whichever account the default login is
    /// (#343). A verdict written before this was recorded is taken to be, so
    /// it is re-gated once rather than trusted across a switch.
    var followsLogin: Bool { bare("followsLogin") != "false" }

    /// When a GO runs out (#313). Nil for a pause, for a verdict written
    /// before there was one, and for one that cannot be read: the shelf
    /// life alone then decides, as it did.
    var goUntil: Date? {
        guard let stamp = quoted("goUntil"), !stamp.isEmpty else { return nil }
        return PaceFormat.isoFormatter.date(from: stamp)
    }
}

/// An exclusive, non-blocking lock beside a state file, so that of many
/// readers finding one stale verdict, one re-gates (#266).
///
/// `flock(2)` on a file that stays in place rather than a lock directory:
/// the kernel drops the lock when its holder exits, however it exits, so a
/// reader killed mid-refresh leaves nothing behind for the next one to wait
/// out or break. The empty `.lock` file stays; `pruneSessionFiles` removes it
/// with its state file.
final class PaceRefreshLock {
    enum Outcome { case acquired, held, unavailable }

    private let path: String
    private var fd: Int32 = -1
    private var locked = false

    init(path: String) { self.path = path }
    deinit { release() }

    func acquire() -> Outcome {
        if locked { return .acquired }
        if fd < 0 {
            try? FileManager.default.createDirectory(
                atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            fd = open(path, O_CREAT | O_RDWR | O_CLOEXEC, 0o644)
            if fd < 0 { return .unavailable }
        }
        if flock(fd, LOCK_EX | LOCK_NB) == 0 {
            locked = true
            return .acquired
        }
        return errno == EWOULDBLOCK ? .held : .unavailable
    }

    func release() {
        guard fd >= 0 else { return }
        if locked { flock(fd, LOCK_UN) }
        close(fd)
        fd = -1
        locked = false
    }
}
