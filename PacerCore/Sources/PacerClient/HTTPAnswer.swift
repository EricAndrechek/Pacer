import Foundation

struct HTTPRequest: Sendable {
    enum Method: String, Sendable { case get = "GET", put = "PUT", post = "POST", delete = "DELETE" }

    var method = Method.get
    var path: String
    /// JSON.
    var body: String?
    /// How long a read waits for the next byte, where the usual is too short: a token that is added
    /// is first asked with at Anthropic.
    var patience: Duration?

    var text: String {
        let length = body.map { "Content-Length: \($0.utf8.count)\r\n" } ?? ""
        return "\(method.rawValue) \(path) HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\(length)\r\n\(body ?? "")"
    }
}

/// An answer as it comes in over a `SocketLine`: the head at once, the body piece by piece.
/// As much of HTTP/1.1 as the daemon speaks: a body with a length, in chunks, or up to the end
/// of the connection.
struct HTTPAnswer {
    let status: Int
    private let headers: [String: String]
    private let line: SocketLine
    private var waiting: Data
    private var body: Body

    private enum Body {
        case length(Int)
        case chunked
        case untilTheEnd
        case over
    }

    /// Sends `request` on `line` and waits for the head of the answer.
    init(to request: HTTPRequest, on line: SocketLine) throws {
        try line.send(request.text)
        self.line = line
        waiting = Data()
        guard let head = try Self.take(upTo: Data("\r\n\r\n".utf8), of: &waiting, from: line) else {
            throw PacerClientError.brokenOff
        }
        let rows = String(decoding: head, as: UTF8.self).components(separatedBy: "\r\n")
        let first = rows[0].split(separator: " ")
        guard first.count >= 2, first[0].hasPrefix("HTTP/1."), let status = Int(first[1]) else {
            throw PacerClientError.unreadable
        }
        self.status = status
        headers = rows.dropFirst().reduce(into: [:]) { headers, row in
            guard let colon = row.firstIndex(of: ":") else { return }
            headers[row[..<colon].lowercased()] = row[row.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        if headers["transfer-encoding"]?.lowercased() == "chunked" {
            body = .chunked
        } else if let length = headers["content-length"].flatMap({ Int($0) }) {
            body = .length(length)
        } else {
            body = .untilTheEnd
        }
    }

    func header(_ name: String) -> String? { headers[name.lowercased()] }

    /// The next piece of the body, and nil at its end. `.brokenOff` when the connection ended
    /// before the body did. One without a length cannot tell.
    mutating func next() throws -> Data? {
        switch body {
        case .over:
            return nil
        case .length(let left):
            guard left > 0 else { return nil }
            guard let piece = try some() else { throw PacerClientError.brokenOff }
            let mine = piece.prefix(left)
            body = .length(left - mine.count)
            return mine
        case .chunked:
            return try chunk()
        case .untilTheEnd:
            return try some()
        }
    }

    mutating func whole() throws -> Data {
        var all = Data()
        while let piece = try next() { all.append(piece) }
        return all
    }

    private mutating func some() throws -> Data? {
        if waiting.isEmpty { return try line.read() }
        defer { waiting = Data() }
        return waiting
    }

    private mutating func chunk() throws -> Data? {
        let newline = Data("\r\n".utf8)
        guard let size = try Self.take(upTo: newline, of: &waiting, from: line),
              let count = Int(String(decoding: size.prefix { $0 != UInt8(ascii: ";") }, as: UTF8.self), radix: 16)
        else { throw PacerClientError.brokenOff }
        guard count > 0 else {
            body = .over
            return nil
        }
        while waiting.count < count + newline.count {
            guard let piece = try line.read() else { throw PacerClientError.brokenOff }
            waiting.append(piece)
        }
        let piece = Data(waiting.prefix(count))
        waiting = Data(waiting.dropFirst(count + newline.count))
        return piece
    }

    /// What stands before `mark`, which is taken too. Nil when the connection ends first.
    private static func take(upTo mark: Data, of waiting: inout Data, from line: SocketLine) throws -> Data? {
        while true {
            if let found = waiting.range(of: mark) {
                let before = Data(waiting[..<found.lowerBound])
                waiting = Data(waiting[found.upperBound...])
                return before
            }
            // 64 kB is what the daemon takes of us.
            guard waiting.count < 64 * 1024 else { throw PacerClientError.unreadable }
            guard let piece = try line.read() else { return nil }
            waiting.append(piece)
        }
    }
}
