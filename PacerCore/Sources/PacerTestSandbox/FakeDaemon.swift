import Darwin
import Foundation
import Synchronization

/// A socket that answers with whatever bytes a test says, to show what the client does when the
/// daemon does not behave.
public final class FakeDaemon: Sendable {
    public struct Request: Sendable {
        /// `GET`, or `PUT` and `DELETE` with what there is to change.
        public let method: String
        public let path: String
        public let body: String
        /// How many came before it, at this socket.
        public let number: Int
        fileprivate let line: Line
        fileprivate let ended: Ended

        /// False once the client is gone.
        @discardableResult
        public func send(_ text: String) -> Bool {
            let bytes = Array(text.utf8)
            return write(line.number, bytes, bytes.count) == bytes.count
        }

        public func answer(_ status: String = "200 OK", _ headers: String = "", body: String) {
            send("HTTP/1.1 \(status)\r\nContent-Length: \(body.utf8.count)\r\n\(headers)\r\n\(body)")
        }

        /// As when the daemon ends in the middle of an answer.
        public func hangUp() { line.end() }

        /// Waits for the client to hang up.
        public func waitForTheEnd() {
            var byte: UInt8 = 0
            while read(line.number, &byte, 1) > 0 {}
            ended.count.withLock { $0 += 1 }
        }
    }

    /// The connection to one client. A test can keep the request and hang up, or say more, long
    /// after the client is gone, so the number stays this one's until nobody has it any more: closed
    /// before, it was soon another test's connection, which was cut off or got words of this one.
    fileprivate final class Line: Sendable {
        let number: Int32
        init(_ number: Int32) { self.number = number }
        /// For the client it is as if it were closed.
        func end() { shutdown(number, SHUT_RDWR) }
        deinit { close(number) }
    }

    public final class Ended: Sendable { public let count = Mutex(0) }
    private final class Asked: Sendable {
        let paths = Mutex<[String]>([])
        let changes = Mutex<[String]>([])
    }

    public let socket: String
    /// Connections that the client ended, of those that `waitForTheEnd`.
    public let ended = Ended()
    /// Closed to have the thread that accepts end, and nil once it has.
    private let bell: Mutex<Int32?>
    /// Said by that thread once nobody listens any more.
    private let isClosed = DispatchSemaphore(value: 0)
    private let asked = Asked()

    /// Every path, also of what was changed.
    public var questions: [String] { asked.paths.withLock { $0 } }
    /// What was changed, as `PUT /v1/settings/alerts.on true`.
    public var changes: [String] { asked.changes.withLock { $0 } }

    public static func place() -> String {
        TestSandbox.path + String(UInt32.random(in: 0 ... .max), radix: 36)
    }

    public init(at socket: String = place(), _ answer: @escaping @Sendable (Request) -> Void) {
        self.socket = socket
        signal(SIGPIPE, SIG_IGN)
        let listener = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        unlink(socket)
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        precondition(socket.utf8.count < 104, "\(socket) is too long for a socket")
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: socket.utf8) }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        precondition(bound == 0 && listen(listener, 16) == 0, "no socket at \(socket)")
        var pipes: [Int32] = [-1, -1]
        precondition(pipe(&pipes) == 0, "no pipe")
        let (rung, bell) = (pipes[0], pipes[1])
        self.bell = Mutex(bell)
        // So that a client that was gone again before it was accepted holds nobody up.
        _ = fcntl(listener, F_SETFL, O_NONBLOCK)
        Thread { [asked, ended, isClosed] in
            // Closed here and nowhere else. `stop` closed it once, and this thread went on to accept
            // at a number that was by then another daemon's, whose clients it took.
            defer {
                close(listener)
                close(rung)
                isClosed.signal()
            }
            while true {
                var waits = [pollfd(fd: listener, events: Int16(POLLIN), revents: 0),
                             pollfd(fd: rung, events: Int16(POLLIN), revents: 0)]
                guard poll(&waits, 2, -1) > 0 else { continue }
                guard waits[1].revents == 0 else { return }
                let number = accept(listener, nil, nil)
                guard number >= 0 else { continue }
                _ = fcntl(number, F_SETFL, 0)
                let line = Line(number)
                Thread {
                    defer { line.end() }
                    var head = Data()
                    var byte: UInt8 = 0
                    while !head.suffix(4).elementsEqual(Data("\r\n\r\n".utf8)), read(line.number, &byte, 1) == 1 {
                        head.append(byte)
                    }
                    let words = String(decoding: head, as: UTF8.self).split(separator: " ", maxSplits: 2).map(String.init)
                    guard words.count == 3 else { return }
                    let (method, path) = (words[0], words[1])
                    var body = Data()
                    while body.count < Self.length(words[2]), read(line.number, &byte, 1) == 1 { body.append(byte) }
                    let text = String(decoding: body, as: UTF8.self)
                    let number = asked.paths.withLock { paths in
                        paths.append(path)
                        return paths.count - 1
                    }
                    if method != "GET" {
                        asked.changes.withLock {
                            $0.append([method, path, text].filter { !$0.isEmpty }.joined(separator: " "))
                        }
                    }
                    answer(Request(method: method, path: path, body: text, number: number, line: line, ended: ended))
                }.start()
            }
        }.start()
    }

    private static func length(_ headers: String) -> Int {
        let rows = headers.components(separatedBy: "\r\n")
        let row = rows.first { $0.lowercased().hasPrefix("content-length:") }
        return row?.split(separator: ":").last.flatMap { Int($0.trimmingCharacters(in: .whitespaces)) } ?? 0
    }

    /// As when the daemon ends: nobody listens there any more.
    public func stop() {
        let isFirst = bell.withLock { bell in
            defer { bell = nil }
            return bell.map { close($0) } != nil
        }
        if isFirst { isClosed.wait() }
        unlink(socket)
    }

    deinit { stop() }
}
