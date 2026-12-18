import Foundation
import PacerCore
@testable import PacerPace

/// Runs one gate vector through the real `Pace.run`: its world served as
/// Pacer's API would, its clock, its files in a sandbox home.
///
/// Every vector starts at the same moment, `start`, and says its times as
/// seconds from it. The CLI prints clocks in the machine's time zone and
/// stamps in UTC, so a run here starts at `start`'s wall-clock time in this
/// machine's zone, and the stamps are moved back: the vectors read as if
/// written in UTC, and come out the same on every machine.
final class GateVectorRun {

    /// A Wednesday, weeks from any daylight-saving change.
    static let start = PaceFormat.isoFormatter.date(from: "2026-01-14T09:00:00Z")!
    private static let zone = TimeInterval(TimeZone.current.secondsFromGMT(for: start))
    private static let origin = start.addingTimeInterval(-zone)

    private let vector: GateVector
    private let box: PaceSandbox
    private var elapsed = 0.0
    private var world: GateVector.World
    private var pending: ArraySlice<GateVector.Change>
    /// When each part of the world was last set: its times count from there.
    private var setAt: [PartialKeyPath<GateVector.World>: Double] = [:]
    private var lock: PaceRefreshLock?
    private var env: [String: String] = [:]
    private var reads = 0
    private var sleeps = 0
    private var failure: String?

    private init(_ vector: GateVector) throws {
        self.vector = vector
        world = vector.world
        pending = (vector.changes ?? [])[...]
        box = try PaceSandbox(metrics: nil)
    }

    struct Failed: Error, CustomStringConvertible { let description: String }

    /// The vector with every step's `expect` as the Swift rules answer it.
    static func answered(_ vector: GateVector) throws -> GateVector {
        try GateVectorRun(vector).run()
    }

    private func run() throws -> GateVector {
        var answered = vector
        try FileManager.default.createDirectory(atPath: paceFolder, withIntermediateDirectories: true)
        env = environment(nil)
        if let lines = vector.stateFile {
            let text = Self.moved(lines.joined(separator: "\n") + "\n", by: -Self.zone)
            try text.write(toFile: statePath(nil), atomically: true, encoding: .utf8)
        }
        became(vector.world)
        applyChanges(upTo: 0)
        for index in vector.steps.indices {
            let step = vector.steps[index]
            if let at = step.at {
                guard at >= elapsed else { throw Failed(description: "\(vector.name): step \(index) starts before the last one ended, at \(elapsed)") }
                advance(to: at)
            }
            answered.steps[index].expect = take(step, last: index == vector.steps.count - 1)
            if let failure { throw Failed(description: "\(vector.name): \(failure)") }
        }
        return answered
    }

    private func take(_ step: GateVector.Step, last: Bool) -> GateVector.Expect {
        env = environment(step.env)
        let out = PaceCapture(), err = PaceCapture()
        let began = elapsed
        (reads, sleeps) = (0, 0)
        let exit = Pace.run(step.args.map(inHome), environment: env, io: io(out: out.append, err: err.append))
        let took = ((elapsed - began) * 10).rounded() / 10
        let path = statePath(step.args)
        var expect = GateVector.Expect(
            exit: exit, took: took > 0 ? took : nil, reads: step.args.first == "status" ? reads : nil,
            out: lines(out.text), err: err.text.isEmpty ? nil : lines(err.text), verdict: verdict(at: path))
        guard last else { return expect }
        if vector.show?.contains("state_file") == true {
            expect.stateFile = (try? String(contentsOfFile: path, encoding: .utf8)).map(lines)
        }
        if vector.show?.contains("files") == true {
            expect.files = (try? FileManager.default.contentsOfDirectory(atPath: paceFolder))?.sorted()
        }
        return expect
    }

    // MARK: - The world

    private func io(out: @escaping (String) -> Void, err: @escaping (String) -> Void, frozen: Bool = false) -> PaceIO {
        PaceIO(
            out: out, err: err, now: { [self] in now },
            sleep: { [self] seconds in
                guard !frozen else { return }
                sleeps += 1
                if sleeps > 20_000 {
                    failure = "a wait that never ends"
                    world.pacer = "off"
                }
                advance(to: elapsed + seconds)
            },
            get: { [self] in answer($0) },
            gitBranch: { _ in nil },
            nap: { [self] seconds in if !frozen { advance(to: elapsed + seconds) } },
            loginMarker: { [self] in
                world.defaultLogin.map {
                    let changed = date(-$0.changedAgo, from: \.defaultLogin)
                    return DefaultLoginMarker(accountId: $0.account, since: changed, changedAt: changed)
                }
            })
    }

    private var now: Date { Self.origin.addingTimeInterval(elapsed) }

    /// `seconds` after that part of the world was set.
    private func date(_ seconds: Double, from part: PartialKeyPath<GateVector.World>) -> Date {
        Self.origin.addingTimeInterval((setAt[part] ?? 0) + seconds)
    }

    private func age(of part: PartialKeyPath<GateVector.World>) -> Double { elapsed - (setAt[part] ?? 0) }

    private func advance(to time: Double) {
        applyChanges(upTo: time)
        elapsed = max(elapsed, time)
        beat()
    }

    private func applyChanges(upTo time: Double) {
        // A hair over: the naps of a status waiting on a lock add up in tenths.
        while let change = pending.first, change.at <= time + 1e-6 {
            pending.removeFirst()
            elapsed = max(elapsed, change.at)
            if let patch = change.world { became(patch) }
            if let args = change.run {
                let keptReads = reads
                _ = Pace.run(args.map(inHome), environment: env, io: io(out: { _ in }, err: { _ in }, frozen: true))
                reads = keptReads
            }
        }
    }

    private func became(_ patch: GateVector.World) {
        func take<T>(_ key: WritableKeyPath<GateVector.World, T?>) {
            guard let value = patch[keyPath: key] else { return }
            world[keyPath: key] = value
            setAt[key] = elapsed
        }
        take(\.logins)
        take(\.readings)
        take(\.session)
        take(\.profiles)
        take(\.defaultLogin)
        take(\.switcher)
        take(\.pacer)
        take(\.lockHeld)
        take(\.modeFile)
        if patch.lockHeld == true {
            lock = PaceRefreshLock(path: PaceStateFile(path: statePath(nil)).lockPath)
            if lock?.acquire() != .acquired { failure = "the lock was not free" }
        } else if patch.lockHeld == false {
            lock = nil
        }
        if let text = patch.modeFile, let path = PaceModeFile.path(home: home, sessionId: env["CLAUDE_CODE_SESSION_ID"]) {
            try? text.write(toFile: path, atomically: true, encoding: .utf8)
        }
        beat()
    }

    /// The switcher's heartbeat file as it is at this moment.
    private func beat() {
        guard let switcher = world.switcher else { return }
        let path = PaceRotation.path(home: home, environment: [:])
        if let text = switcher.text {
            try? text.write(toFile: path, atomically: true, encoding: .utf8)
            return
        }
        var object: [String: Any] = ["v": 1, "holding": switcher.holding ?? false, "targets": switcher.targets ?? [],
                                     "active": switcher.active ?? ""]
        let written = switcher.running == true ? now : date(-(switcher.writtenAgo ?? 0), from: \.switcher)
        object["updatedAt"] = PaceFormat.utcStamp(written)
        if let ahead = switcher.nextRoomAhead { object["nextRoomAt"] = PaceFormat.utcStamp(now.addingTimeInterval(ahead)) }
        if let room = switcher.nextRoomIn { object["nextRoomAt"] = PaceFormat.utcStamp(date(room, from: \.switcher)) }
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return }
        FileManager.default.createFile(atPath: path, contents: data)
    }

    // MARK: - Pacer's answers

    private func answer(_ request: URLRequest) -> PaceResponse? {
        guard let url = request.url, let parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        let query = Dictionary((parts.queryItems ?? []).map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { a, _ in a })
        let pacer = world.pacer ?? "up"
        if pacer == "off" { return nil }
        if let status = Int(pacer) { return PaceResponse(status: status, body: "refused\nand why") }
        switch parts.path {
        case "/metrics":
            reads += 1
            return windows(query)
        case "/v1/session":
            return session(id: query["id"] ?? "")
        default:
            return PaceResponse(status: 404, body: "")
        }
    }

    private var accounts: [String] {
        var seen = Set<String>()
        let all = (world.logins ?? []).map(\.account) + (world.readings ?? []).map(\.account)
        return all.filter { seen.insert($0).inserted }
    }

    private func windows(_ query: [String: String]) -> PaceResponse {
        let wanted: String?
        let resolved = PacerAccountQuery.resolve(
            query,
            account: { raw in
                let matches = accounts.filter { $0.hasPrefix(raw) }
                guard matches.count == 1 else { throw PacerAccountsBuilder.ResolveError.unknownAccount(known: accounts.sorted()) }
                return matches[0]
            },
            configDir: { world.profiles?[$0] })
        switch resolved {
        case .rejected(let why): return PaceResponse(status: 400, body: why)
        case .all: wanted = nil
        case .scoped(let account): wanted = account
        }
        var text = ""
        func point(_ name: String, _ value: Double?, _ labels: [(String, String)]) {
            guard let value else { return }
            let list = labels.map { "\($0.0)=\"\($0.1)\"" }.joined(separator: ",")
            text += "\(name){\(list)} \(PacerMetrics.renderValue(value))\n"
        }
        let age = age(of: \.readings)
        // Whole seconds, never negative, as Pacer serves them.
        func left(_ seconds: Double?) -> Double? { seconds.map { max(0, ($0 - age).rounded(.towardZero)) } }
        func old(_ seconds: Double?) -> Double? { seconds.map { max(0, ($0 + age).rounded(.towardZero)) } }
        for r in (world.pacer == "no windows" ? [] : world.readings ?? []) where wanted == nil || r.account == wanted {
            let at = [("account", r.account), ("window", r.window)]
            point("pacer_rate_limit_used_ratio", r.used.map { $0 / 100 }, at)
            point("pacer_rate_limit_reset_seconds", left(r.resetsIn), at)
            point("pacer_rate_limit_will_hit", r.fillsIn == nil ? 0 : 1, at)
            point("pacer_rate_limit_hit_eta_seconds", left(r.fillsIn), at)
            point("pacer_rate_limit_burn_percent_per_hour", r.forecastBurn, at)
            point("pacer_rate_limit_recent_burn_percent_per_hour", r.halfHourBurn, at)
            point("pacer_rate_limit_short_burn_percent_per_hour", r.tenMinuteBurn, at)
            point("pacer_rate_limit_coverage_seconds", r.readFor, at)
            point("pacer_rate_limit_sample_age_seconds", old(r.readAgo), at)
            guard let live = r.live else { continue }
            point("pacer_rate_limit_live_used_ratio", live.used / 100, at)
            point("pacer_rate_limit_live_whole_ratio", live.used.rounded(.down) / 100, at)
            point("pacer_rate_limit_live_estimate", live.estimate ? 1 : 0, at)
            point("pacer_rate_limit_live_age_seconds", old(live.age), at)
            if let basis = live.basis { point("pacer_rate_limit_live_basis_info", 1, at + [("basis", basis)]) }
        }
        // Pacer names its logins only when there are several, and then all of them.
        if let logins = world.logins, logins.count > 1 {
            for login in logins {
                point("pacer_account_info", 1, [("account", login.account), ("plan", login.plan ?? "unknown"),
                                                ("active", login.active == true ? "true" : "false")])
                point("pacer_account_active_sessions", Double(login.sessions ?? 0), [("account", login.account)])
            }
        }
        return PaceResponse(status: 200, body: text + "pacer_up 1\n")
    }

    private func session(id: String) -> PaceResponse {
        guard let session = world.session, session.model != nil || session.models != nil || session.account != nil else {
            return PaceResponse(status: 404, body: "No turns recorded for that session yet\n")
        }
        var object: [String: Any] = ["sessionId": id]
        object["model"] = session.model
        object["models"] = session.models ?? session.model.map { [$0] } ?? []
        object["currentAccountId"] = session.account
        object["mayStillBillAccountIds"] = session.mayStillBill
        func stamp(_ ago: Double?) -> String? { ago.map { PaceFormat.utcStamp(date(-$0, from: \.session)) } }
        object["currentAccountSince"] = stamp(session.accountSinceAgo)
        object["mayStillBillSince"] = stamp(session.mayStillBillSinceAgo)
        // One key to a line, as the API prints it and the CLI reads it.
        let data = (try? JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys])) ?? Data()
        return PaceResponse(status: 200, body: String(decoding: data, as: UTF8.self))
    }

    // MARK: - Files and text

    private var home: String { box.dir.path }
    private var paceFolder: String { home + "/.claude/pace" }

    private func inHome(_ text: String) -> String { text.hasPrefix("~/") ? home + text.dropFirst() : text }

    /// Never `PACE_STATE` of the process running the tests: built from nothing.
    private func environment(_ step: [String: String]?) -> [String: String] {
        var all = (vector.env ?? [:]).merging(step ?? [:]) { _, new in new }.mapValues(inHome)
        all["HOME"] = home
        return all
    }

    /// Where this run keeps its verdict. It repeats the CLI's rule to find the
    /// file; a vector with `show: ["files"]` is what pins the rule.
    private func statePath(_ args: [String]?) -> String {
        if let args, let flag = args.firstIndex(of: "--state"), flag + 1 < args.count { return inHome(args[flag + 1]) }
        if let path = env["PACE_STATE"] { return path }
        if let run = env["PACE_RUN"] { return paceFolder + "/state-\(run).json" }
        if let tag = PaceStateFile.sessionTag(env["CLAUDE_CODE_SESSION_ID"]) { return paceFolder + "/state-session-\(tag).json" }
        return paceFolder + "/state.json"
    }

    private func verdict(at path: String) -> GateVector.Verdict? {
        let file = PaceStateFile(path: path)
        guard file.exists else { return nil }
        func text(_ value: String?) -> String? { value.flatMap { $0.isEmpty || $0 == "null" ? nil : lines($0).first } }
        var verdict = GateVector.Verdict(status: file.quoted("status") ?? "")
        verdict.goUntil = text(file.quoted("goUntil"))
        if verdict.status == "paused" {
            verdict.window = text(file.quoted("tripIdentity"))
            verdict.account = text(file.quoted("tripAccount"))
            verdict.used = text(file.bare("usedPercent"))
            verdict.limit = text(file.bare("tripLimit"))
            verdict.resetsIn = text(file.bare("resetsInSeconds"))
            verdict.switch = text(file.quoted("switch"))
        }
        let kept = PaceStateFile.slots(in: (try? String(contentsOfFile: path, encoding: .utf8)) ?? "").map(\.key)
        if kept.count > 1 { verdict.kept = kept }
        return verdict
    }

    private func lines(_ text: String) -> [String] {
        var lines = Self.moved(text, by: Self.zone).replacingOccurrences(of: home, with: "~")
            .components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
        return lines
    }

    /// `text` with every UTC stamp and `22:41Z` moved by whole minutes.
    private static func moved(_ text: String, by seconds: TimeInterval) -> String {
        guard seconds != 0 else { return text }
        func replace(_ text: String, _ pattern: String, _ change: (String) -> String) -> String {
            guard let regex = try? NSRegularExpression(pattern: pattern) else { return text }
            var result = text
            for match in regex.matches(in: text, range: NSRange(text.startIndex..., in: text)).reversed() {
                guard let range = Range(match.range, in: result) else { continue }
                result.replaceSubrange(range, with: change(String(result[range])))
            }
            return result
        }
        let stamps = replace(text, #"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"#) { stamp in
            PaceFormat.isoFormatter.date(from: stamp).map { PaceFormat.utcStamp($0.addingTimeInterval(seconds)) } ?? stamp
        }
        return replace(stamps, #"(?<![\d:T])\d\d:\d\dZ"#) { clock in
            let part = clock.dropLast().split(separator: ":").compactMap { Int($0) }
            let minutes = (part[0] * 60 + part[1] + Int(seconds / 60) + 2_880) % 1_440
            return String(format: "%02d:%02dZ", minutes / 60, minutes % 60)
        }
    }
}
