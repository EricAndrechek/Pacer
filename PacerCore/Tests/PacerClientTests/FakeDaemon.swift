import Darwin
import Foundation
import PacerTestSandbox
import Synchronization

/// A socket that answers with whatever bytes a test says, to show what the client does when the
/// daemon does not behave.
final class FakeDaemon: Sendable {
    struct Request: Sendable {
        let path: String
        /// How many came before it, at this socket.
        let number: Int
        fileprivate let line: Int32
        let ended: Ended

        /// False once the client is gone.
        @discardableResult
        func send(_ text: String) -> Bool {
            let bytes = Array(text.utf8)
            return write(line, bytes, bytes.count) == bytes.count
        }

        func answer(_ status: String = "200 OK", _ headers: String = "", body: String) {
            send("HTTP/1.1 \(status)\r\nContent-Length: \(body.utf8.count)\r\n\(headers)\r\n\(body)")
        }

        /// Waits for the client to hang up.
        func waitForTheEnd() {
            var byte: UInt8 = 0
            while read(line, &byte, 1) > 0 {}
            ended.count.withLock { $0 += 1 }
        }
    }

    final class Ended: Sendable { let count = Mutex(0) }

    let socket: String
    /// Connections that the client ended, of those that `waitForTheEnd`.
    let ended = Ended()
    private let listener: Mutex<Int32?>
    private let asked = Mutex<[String]>([])

    var questions: [String] { asked.withLock { $0 } }

    static func place() -> String {
        TestSandbox.path + String(UInt32.random(in: 0 ... .max), radix: 36)
    }

    init(at socket: String = place(), _ answer: @escaping @Sendable (Request) -> Void) {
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
        Thread { [weak self, ended] in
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
                    let path = String(decoding: head, as: UTF8.self).split(separator: " ").dropFirst().first ?? ""
                    let number = self?.asked.withLock { asked in
                        asked.append(String(path))
                        return asked.count - 1
                    }
                    guard let number else { return }
                    answer(Request(path: String(path), number: number, line: line, ended: ended))
                }.start()
            }
        }.start()
    }

    /// As when the daemon ends: nobody listens there any more.
    func stop() {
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

/// Waits until `true`, and gives up after a time that a loaded Mac still keeps.
func eventually(_ what: @Sendable () -> Bool) async -> Bool {
    for _ in 0..<500 {
        if what() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return what()
}
