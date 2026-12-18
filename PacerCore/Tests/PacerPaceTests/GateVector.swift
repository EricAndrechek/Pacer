import Foundation

/// The gate vectors in `core/testdata/gate/*.json` (#691): what the Rust core
/// must answer to prove it pauses as this CLI does. The inputs are written by
/// hand; every `expect` is written by the Swift rules (`GateVectorTests`).
/// `core/docs/gate.md` describes the format for whoever reads it without Swift.
///
/// Keys are snake_case in the files. Unknown keys are caught: a file is
/// compared with what it decodes and encodes back to.
struct GateVectorFile: Codable {
    var about: String
    var vectors: [GateVector]
}

struct GateVector: Codable {
    var name: String
    /// One sentence, for whoever meets a failure.
    var proves: String
    /// The rule in `gate.md` it pins.
    var rule: String
    /// What a core needs beyond readings and burn: `forecast`, `live`.
    var needs: [String]?
    /// The question in `gate.md` about whether this is meant.
    var doubt: String?
    var env: [String: String]?
    var world: World
    var changes: [Change]?
    /// The state file before the first step, one line each.
    var stateFile: [String]?
    /// Also compare `state_file` (its whole text) or `files` (the names in
    /// the state folder) after the last step.
    var show: [String]?
    var steps: [Step]

    /// What is true outside the command line. A change replaces the keys it
    /// has and leaves the rest.
    struct World: Codable {
        var logins: [Login]?
        var readings: [Reading]?
        var session: Session?
        /// Config folder → the login signed into it.
        var profiles: [String: String]?
        var defaultLogin: DefaultLogin?
        var switcher: Switcher?
        /// `up` (when absent), `off`, `no windows`, or an HTTP status.
        var pacer: String?
        /// Another process holds the lock beside the state file.
        var lockHeld: Bool?
        /// The text of this session's `mode-session-….json`.
        var modeFile: String?
    }

    struct Change: Codable {
        /// Seconds after the start. Applied before anything looks at that time.
        var at: Double
        var world: World?
        /// Another process runs this command on the same state folder.
        var run: [String]?
    }

    struct Login: Codable {
        var account: String
        var active: Bool?
        var plan: String?
        var sessions: Int?
    }

    /// Times are seconds from when this reading entered the world, and move
    /// with the clock: a wait reaches the reset, a reading grows old.
    struct Reading: Codable {
        var account: String
        var window: String
        /// Absent: Pacer knows the window but has no reading of it.
        var used: Double?
        var resetsIn: Double?
        var readAgo: Double?
        /// How long the readings have run without a gap.
        var readFor: Double?
        var halfHourBurn: Double?
        var tenMinuteBurn: Double?
        /// The forecast engine's smoothed slope, and when it has the window full.
        var forecastBurn: Double?
        var fillsIn: Double?
        var live: Live?
    }

    /// The estimate between readings (#318).
    struct Live: Codable {
        var used: Double
        var estimate: Bool
        var basis: String?
        var age: Double?
    }

    struct Session: Codable {
        var model: String?
        var models: [String]?
        var account: String?
        /// Set when the session is on the default login, which a switch moves.
        var accountSinceAgo: Double?
        var mayStillBill: [String]?
        var mayStillBillSinceAgo: Double?
    }

    /// The default login as Pacer last wrote it down.
    struct DefaultLogin: Codable {
        var account: String
        var changedAgo: Double
    }

    /// An account switcher's heartbeat file.
    struct Switcher: Codable {
        /// Rewrites its heartbeat all the time; else it is as old as `writtenAgo` says.
        var running: Bool?
        var writtenAgo: Double?
        var active: String?
        var holding: Bool?
        var targets: [String]?
        /// When it expects room: a fixed time, this long after it entered the world.
        var nextRoomIn: Double?
        /// The same, always this far ahead of now.
        var nextRoomAhead: Double?
        /// The file's whole text instead.
        var text: String?
    }

    struct Step: Codable {
        /// Seconds after the start; absent, when the step before it ended.
        var at: Double?
        var args: [String]
        var env: [String: String]?
        var expect: Expect?
    }

    struct Expect: Codable, Equatable {
        var exit: Int32
        /// Seconds the command took by the clock; absent for none.
        var took: Double?
        /// For `status`: how often it read Pacer's windows.
        var reads: Int?
        var out: [String]
        var err: [String]?
        var verdict: Verdict?
        var stateFile: [String]?
        var files: [String]?
    }

    /// The state file's latest verdict.
    struct Verdict: Codable, Equatable {
        var status: String
        var goUntil: String?
        var window: String?
        var account: String?
        var used: String?
        var limit: String?
        var resetsIn: String?
        var `switch`: String?
        /// Every verdict the file keeps, when there is more than the latest.
        var kept: [String]?
    }
}

/// The measured climb from raw readings (`core/testdata/gate/burn.json`).
struct BurnVectorFile: Codable {
    var about: String
    var vectors: [BurnVector]
}

struct BurnVector: Codable {
    var name: String
    var proves: String
    var rule: String
    var window: String
    /// `[seconds ago, percent, seconds until its reset or null]`, oldest first.
    var readings: [[Double?]]
    var expect: Expect?

    struct Expect: Codable, Equatable {
        var halfHourBurn: Double?
        var tenMinuteBurn: Double?
        var readFor: Double?
    }
}

/// JSON as a person reads a list of cases: an object or array that fits on a
/// line stays on it, and keys come in the order the types above name them.
enum GateVectorText {
    static let width = 150
    private static let keys = [
        "about", "vectors", "name", "proves", "rule", "needs", "doubt", "env", "world", "changes", "state_file",
        "show", "steps", "at", "run", "args", "logins", "readings", "session", "profiles", "default_login", "switcher",
        "pacer", "lock_held", "mode_file", "status", "go_until", "account", "window", "active", "plan", "sessions", "used", "limit",
        "resets_in", "read_ago", "read_for", "half_hour_burn", "ten_minute_burn", "forecast_burn", "fills_in", "live",
        "estimate", "basis", "age", "expect", "exit", "took", "reads", "out", "err", "verdict",
        "switch", "kept", "files",
    ]
    private static let rank = Dictionary(keys.enumerated().map { ($0.element, $0.offset) }, uniquingKeysWith: { a, _ in a })

    static func render<T: Encodable>(_ value: T) throws -> String {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return try text(JSONSerialization.jsonObject(with: encoder.encode(value)), indent: 0) + "\n"
    }

    static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(type, from: data)
    }

    private static func text(_ value: Any, indent: Int) throws -> String {
        let pad = String(repeating: " ", count: indent + 2), end = String(repeating: " ", count: indent)
        if let object = value as? [String: Any] {
            let ordered = object.keys.sorted { (rank[$0] ?? .max, $0) < (rank[$1] ?? .max, $1) }
            let parts = try ordered.map { try scalar($0) + ": " + text(object[$0]!, indent: indent + 2) }
            return wrap(parts, "{", "}", pad: pad, end: end)
        }
        if let array = value as? [Any] {
            return wrap(try array.map { try text($0, indent: indent + 2) }, "[", "]", pad: pad, end: end)
        }
        return try scalar(value)
    }

    private static func wrap(_ parts: [String], _ open: String, _ close: String, pad: String, end: String) -> String {
        let line = open + parts.joined(separator: ", ") + close
        if line.count + end.count <= width, !line.contains("\n") { return line }
        return open + "\n" + parts.map { pad + $0 }.joined(separator: ",\n") + "\n" + end + close
    }

    private static func scalar(_ value: Any) throws -> String {
        // Not left to Foundation, which has written 0.2 as 0.20000000000000001:
        // the files are compared as text, on every macOS the tests run on.
        if let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() {
            let double = number.doubleValue
            return double == double.rounded() ? String(Int(double)) : "\(double)"
        }
        let data = try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed, .withoutEscapingSlashes])
        return String(decoding: data, as: UTF8.self)
    }
}
