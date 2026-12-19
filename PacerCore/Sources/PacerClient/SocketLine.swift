import Darwin
import Foundation
import Synchronization

/// One connection to the daemon's socket, for one request.
///
/// Reads block the thread they are on, which is never one of Swift's: `PacerClient` runs each
/// connection on a queue of its own. `cancel` may come from any thread and ends a read at once.
final class SocketLine: Sendable {
    /// The file descriptor, and nil once closed, so that a `cancel` that comes late cannot shut
    /// down whatever got the same number since.
    private let descriptor: Mutex<Int32?>

    /// Connects, or throws `.away`. `patience` is how long a read waits for the next byte.
    init(to path: String, patience: Duration) throws {
        let line = socket(AF_UNIX, SOCK_STREAM, 0)
        guard line >= 0 else { throw PacerClientError.away }
        descriptor = Mutex(line)
        do {
            try Self.connect(line, to: path)
        } catch {
            close()
            throw error
        }
        // A daemon that ends while we write must not end the app.
        var on: Int32 = 1
        setsockopt(line, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        var wait = timeval(tv_sec: Int(patience.components.seconds),
                           tv_usec: Int32(patience.components.attoseconds / 1_000_000_000_000))
        setsockopt(line, SOL_SOCKET, SO_RCVTIMEO, &wait, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(line, SOL_SOCKET, SO_SNDTIMEO, &wait, socklen_t(MemoryLayout<timeval>.size))
    }

    deinit { close() }

    func send(_ text: String) throws {
        let line = try open()
        var bytes = Array(text.utf8)[...]
        while !bytes.isEmpty {
            let sent = bytes.withUnsafeBytes { Darwin.write(line, $0.baseAddress, $0.count) }
            if sent < 0, errno == EINTR { continue }
            guard sent > 0 else { throw PacerClientError.brokenOff }
            bytes = bytes.dropFirst(sent)
        }
    }

    /// What came next, and nil at the end. Throws `.noAnswer` when nothing came for too long.
    func read() throws -> Data? {
        let line = try open()
        var buffer = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            let count = Darwin.read(line, &buffer, buffer.count)
            if count > 0 { return Data(buffer[..<count]) }
            if count == 0 { return nil }
            switch errno {
            case EINTR: continue
            case EAGAIN: throw PacerClientError.noAnswer
            // Reset: the daemon ended, which is an end like any other.
            default: return nil
            }
        }
    }

    func cancel() {
        descriptor.withLock { line in
            if let line { _ = shutdown(line, SHUT_RDWR) }
        }
    }

    func close() {
        descriptor.withLock { line in
            if let line { _ = Darwin.close(line) }
            line = nil
        }
    }

    private func open() throws -> Int32 {
        guard let line = descriptor.withLock({ $0 }) else { throw PacerClientError.brokenOff }
        return line
    }

    private static func connect(_ line: Int32, to path: String) throws {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let fits = path.withCString { text in
            withUnsafeMutableBytes(of: &address.sun_path) { room in
                guard strlen(text) < room.count else { return false }
                room.copyMemory(from: UnsafeRawBufferPointer(start: text, count: strlen(text)))
                return true
            }
        }
        // Longer than the system lets a socket's path be, so nobody can be listening there.
        guard fits else { throw PacerClientError.away }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(line, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else { throw PacerClientError.away }
    }
}
