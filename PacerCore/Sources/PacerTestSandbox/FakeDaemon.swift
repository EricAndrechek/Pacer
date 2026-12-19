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
        fileprivate let line: Int32
        fileprivate let ended: Ended

        /// False once the client is gone.
        @discardableResult
        public func send(_ text: String) -> Bool {
            let bytes = Array(text.utf8)
            return write(line, bytes, bytes.count) == bytes.count
        }

        public func answer(_ status: String = "200 OK", _ headers: String = "", body: String) {
            send("HTTP/1.1 \(status)\r\nContent-Length: \(body.utf8.count)\r\n\(headers)\r\n\(body)")
        }

        /// As when the daemon ends in the middle of an answer.
        public func hangUp() { shutdown(line, SHUT_RDWR) }

        /// Waits for the client to hang up.
        public func waitForTheEnd() {
            var byte: UInt8 = 0
            while read(line, &byte, 1) > 0 {}
            ended.count.withLock { $0 += 1 }
        }
    }

    public final class Ended: Sendable { public let count = Mutex(0) }
    private final class Asked: Sendable {
        let paths = Mutex<[String]>([])
        let changes = Mutex<[String]>([])
    }

    public let socket: String
    /// Connections that the client ended, of those that `waitForTheEnd`.
    public let ended = Ended()
    private let listener: Mutex<Int32?>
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
        self.listener = Mutex(listener)
        Thread { [asked, ended] in
            while true {
                let line = accept(listener, nil, nil)
                guard line >= 0 else { return }
                Thread {
                    defer { close(line) }
                    var head = Data()
                    var byte: UInt8 = 0
                    while !head.suffix(4).elementsEqual(Data("\r\n\r\n".utf8)), read(line, &byte, 1) == 1 {
                        head.append(byte)
                    }
                    let words = String(decoding: head, as: UTF8.self).split(separator: " ", maxSplits: 2).map(String.init)
                    guard words.count == 3 else { return }
                    let (method, path) = (words[0], words[1])
                    var body = Data()
                    while body.count < Self.length(words[2]), read(line, &byte, 1) == 1 { body.append(byte) }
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
        listener.withLock { listener in
            if let listener {
                shutdown(listener, SHUT_RDWR)
                close(listener)
            }
            listener = nil
        }
        unlink(socket)
    }

    deinit { stop() }
}
