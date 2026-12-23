// What `pacer-ui-proto` does for the Rust ones, in Swift: the daemon's folder, one GET per
// connection to its socket, the screen built from the same routes, and `/v1/changes` followed
// on a thread of its own.

import Foundation

enum Proto {
    /// The folder of `PACER_SOCKET`, as `dev-invented.py` prints it, or `PACER_DATA_DIR`. No
    /// default, so that nothing is ever pointed at a real one.
    static let folder: String = {
        let env = ProcessInfo.processInfo.environment
        if let socket = env["PACER_SOCKET"] {
            return (socket as NSString).deletingLastPathComponent
        }
        if let folder = env["PACER_DATA_DIR"] {
            return folder
        }
        FileHandle.standardError.write(Data("set PACER_SOCKET to the socket that dev-invented.py printed\n".utf8))
        exit(2)
    }()

    static var socket: String { (folder as NSString).appendingPathComponent("pacer.sock") }

    static let isDark = ProcessInfo.processInfo.environment["PROTO_THEME"] == "dark"

    /// A connected socket, with reads that give up after `timeout` seconds.
    static func connect(timeout: Int) -> Int32? {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let path = Array(socket.utf8)
        guard path.count < MemoryLayout.size(ofValue: address.sun_path) else {
            close(fd)
            return nil
        }
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            raw.copyBytes(from: path)
            raw[path.count] = 0
        }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        var wait = timeval(tv_sec: timeout, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &wait, socklen_t(MemoryLayout<timeval>.size))
        var quiet: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &quiet, socklen_t(MemoryLayout<Int32>.size))
        if connected != 0 {
            close(fd)
            return nil
        }
        return fd
    }

    static func send(_ fd: Int32, _ path: String) -> Bool {
        let request = Array("GET \(path) HTTP/1.1\r\nHost: localhost\r\n\r\n".utf8)
        return request.withUnsafeBytes { write(fd, $0.baseAddress, $0.count) } == request.count
    }

    /// One GET, and the answer's JSON when it is a 200. The daemon closes the connection once it
    /// has answered; a read waits at most two seconds.
    static func get(_ path: String) -> [String: Any]? {
        guard let fd = connect(timeout: 2) else { return nil }
        defer { close(fd) }
        guard send(fd, path) else { return nil }
        var answer = Data()
        var buffer = [UInt8](repeating: 0, count: 65536)
        while true {
            let count = read(fd, &buffer, buffer.count)
            if count <= 0 { break }
            answer.append(contentsOf: buffer[0..<count])
        }
        guard let split = answer.range(of: Data("\r\n\r\n".utf8)),
              answer.starts(with: Data("HTTP/1.1 200".utf8))
        else { return nil }
        let body = answer[split.upperBound...]
        return (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
    }

    static func waitForDaemon(seconds: Double) {
        let until = Date().addingTimeInterval(seconds)
        while Date() < until {
            if let fd = connect(timeout: 1) {
                close(fd)
                return
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
    }

    // MARK: The first frame, timed as the Rust ones are

    static func sinceLaunch() -> Int? {
        guard let launched = ProcessInfo.processInfo.environment["PROTO_T0_MS"].flatMap(Int.init) else { return nil }
        return max(0, Int(Date().timeIntervalSince1970 * 1000) - launched)
    }

    static func markMain() {
        if let ms = sinceLaunch() { FileHandle.standardError.write(Data("proto: main-ms=\(ms)\n".utf8)) }
    }

    private(set) static var firstFrameMarked = false

    static func markFirstFrame() {
        guard !firstFrameMarked else { return }
        firstFrameMarked = true
        let ms = sinceLaunch().map { "=\($0)" } ?? ""
        FileHandle.standardError.write(Data("proto: first-frame-ms\(ms)\n".utf8))
    }
}

/// How far ahead of even pace a limit is.
enum Band {
    case green, yellow, orange, red

    init(used: Double, even: Double) {
        let ahead = used - even
        if used >= 90 || ahead > 15 { self = .red }
        else if ahead > 10 { self = .orange }
        else if ahead > 5 { self = .yellow }
        else { self = .green }
    }
}

struct Limit: Identifiable, Equatable {
    var id: String
    var label: String
    var short: String
    var used: Double
    var even: Double
    var burnPerHour: Double?
    var band: Band
    var resetsIn: String
    /// x is the share of the window (0 to 1), y the percent used.
    var line: [Point]

    struct Point: Equatable {
        var x: Double
        var y: Double
    }

    var big: String { String(format: "%.0f%% / %.0f%%", used, even) }
    var chip: String { burnPerHour.map { String(format: "%+.1f%%/hr", $0) } ?? "–" }
}

struct Screen: Equatable {
    var revision: Int
    var account: String
    var limits: [Limit]
    var todayUSD: Double?

    var today: String { todayUSD.map { String(format: "$%.2f", $0) } ?? "–" }
    var trayRows: [String] { limits.map { String(format: "%@ %.0f%%", $0.short, $0.used) } }

    /// Everything on the screen, of the account that is signed in. `nil` while no daemon answers.
    static func load() -> Screen? {
        let now = Date()
        guard let accounts = Proto.get("/v1/accounts"),
              let all = accounts["accounts"] as? [[String: Any]]
        else { return nil }
        let active = accounts["activeAccountId"] as? String
        guard let account = all.first(where: { $0["id"] as? String == active }) ?? all.first,
              let id = account["id"] as? String
        else { return nil }
        let name = account["label"] as? String ?? account["displayName"] as? String ?? "Account"

        guard let limits = Proto.get("/v1/limits") else { return nil }
        let revision = limits["revision"] as? Int ?? 0
        let mine = (limits["accounts"] as? [[String: Any]])?.first { $0["account"] as? String == id }
        var windows: [(scoped: Bool, window: [String: Any])] = []
        for (field, value) in mine?["limits"] as? [String: Any] ?? [:] {
            if let scoped = value as? [[String: Any]] {
                windows += scoped.map { (true, $0) }
            } else if field != "scoped", let own = value as? [String: Any] {
                windows.append((false, own))
            }
        }
        func length(_ window: [String: Any]) -> Int { window["lengthSeconds"] as? Int ?? .max }
        windows.sort {
            (length($0.window), $0.scoped ? 1 : 0, $0.window["identity"] as? String ?? "")
                < (length($1.window), $1.scoped ? 1 : 0, $1.window["identity"] as? String ?? "")
        }
        let columns = windows.compactMap { column(account: id, now: now, scoped: $0.scoped, window: $0.window) }

        let day = DateFormatter()
        day.dateFormat = "yyyy-MM-dd"
        let today = day.string(from: now)
        var todayUSD: Double?
        if let rows = Proto.get("/v1/usage?from=\(today)&to=\(today)&account=\(id)")?["rows"] as? [[String: Any]] {
            todayUSD = rows.isEmpty ? 0 : rows[0]["costUSD"] as? Double
        }
        return Screen(revision: revision, account: name, limits: columns, todayUSD: todayUSD)
    }

    private static func column(account: String, now: Date, scoped: Bool, window: [String: Any]) -> Limit? {
        guard let identity = window["identity"] as? String,
              let used = window["usedPercent"] as? Double,
              let length = window["lengthSeconds"] as? Int,
              let resetsAt = (window["resetsAt"] as? String).flatMap(moment)
        else { return nil }
        var label = window["label"] as? String ?? identity
        if scoped {
            // A model's own limit is labelled with the model's id: "claude-fable-5" is "Fable".
            let family = label.hasPrefix("claude-") ? String(label.dropFirst(7)) : label
            let word = family.split(whereSeparator: { $0 == "-" || $0 == " " }).first.map(String.init) ?? family
            label = word.prefix(1).uppercased() + word.dropFirst()
        }
        let start = resetsAt.addingTimeInterval(-Double(length))
        let share = { (at: Date) in at.timeIntervalSince(start) / Double(length) }
        let even = min(max(share(now), 0), 1) * 100

        let stretch = max(length / 400, 1)
        let from = iso.string(from: start)
        let readings = Proto.get(
            "/v1/limits/readings?from=\(from)&account=\(account)&window=\(escape(identity))&stretch=\(stretch)"
        )?["readings"] as? [[String: Any]] ?? []
        var line: [Limit.Point] = readings.compactMap { reading in
            guard reading["window"] as? String == identity,
                  let at = (reading["at"] as? String).flatMap(moment), at >= start,
                  let value = reading["usedPercent"] as? Double
            else { return nil }
            return Limit.Point(x: share(at), y: value)
        }
        line.append(Limit.Point(x: min(share(now), 1), y: used))

        let hours = length / 3600
        let span = hours < 24 ? "\(hours)H" : "\(hours / 24)D"
        let short = scoped ? "\(label.uppercased()) \(span)" : span
        if scoped { label += hours < 24 ? " session" : " week" }
        return Limit(
            id: identity, label: label, short: short, used: used, even: even,
            burnPerHour: window["recentBurnPercentPerHour"] as? Double,
            band: Band(used: used, even: even),
            resetsIn: "resets in " + left(Int(resetsAt.timeIntervalSince(now))),
            line: line
        )
    }

    nonisolated(unsafe) private static let iso: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter
    }()

    nonisolated(unsafe) private static let isoFraction: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter
    }()

    private static func moment(_ text: String) -> Date? {
        iso.date(from: text) ?? isoFraction.date(from: text)
    }

    private static func left(_ seconds: Int) -> String {
        let minutes = max(seconds, 0) / 60
        let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60)
        if d == 0 && h == 0 { return "\(m)m" }
        if d == 0 { return "\(h)h \(m)m" }
        return "\(d)d \(h)h"
    }

    private static func escape(_ text: String) -> String {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-_.~")
        return text.addingPercentEncoding(withAllowedCharacters: allowed) ?? text
    }
}

/// How long the screen may stand without asking again: the even line moves with the clock.
let clock: TimeInterval = 60

/// Follows `/v1/changes` on a thread of its own and hands over a new screen whenever `limits`
/// or `usage` changed, and at least every minute.
func watch(since: Int, changed: @escaping (Screen) -> Void) {
    Thread.detachNewThread {
        var since: Int? = since
        var asked = Date()
        func askAgain() {
            asked = Date()
            if let screen = Screen.load() {
                since = max(screen.revision, since ?? 0)
                changed(screen)
            }
        }
        askAgain()
        while true {
            let path = since.map { "/v1/changes?since=\($0)" } ?? "/v1/changes"
            if let fd = Proto.connect(timeout: 5) {
                if Proto.send(fd, path) {
                    var pending = Data()
                    var buffer = [UInt8](repeating: 0, count: 4096)
                    while true {
                        let count = read(fd, &buffer, buffer.count)
                        if count == 0 { break }
                        if count < 0 {
                            guard errno == EAGAIN || errno == EWOULDBLOCK else { break }
                        } else {
                            pending.append(contentsOf: buffer[0..<count])
                        }
                        var wanted = false
                        while let end = pending.firstIndex(of: UInt8(ascii: "\n")) {
                            let line = String(decoding: pending[pending.startIndex..<end], as: UTF8.self)
                            pending.removeSubrange(pending.startIndex...end)
                            guard line.hasPrefix("data: "),
                                  let event = try? JSONSerialization.jsonObject(with: Data(line.dropFirst(6).utf8)) as? [String: Any]
                            else { continue }
                            if let revision = event["revision"] as? Int { since = revision }
                            let topics = event["topics"] as? [String] ?? []
                            wanted = wanted || topics.contains("limits") || topics.contains("usage")
                        }
                        if wanted || Date().timeIntervalSince(asked) >= clock { askAgain() }
                    }
                }
                close(fd)
            }
            // Gone: whoever comes next may be another daemon, with revisions of its own.
            since = nil
            Thread.sleep(forTimeInterval: 1)
        }
    }
}
