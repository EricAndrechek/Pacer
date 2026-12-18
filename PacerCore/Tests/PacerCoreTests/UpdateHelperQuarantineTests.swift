import Darwin
import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

@Suite("The update helper's download mark")
struct UpdateHelperQuarantineTests {
    private static let mark = "0081;00000000;Safari;"

    private static func set(_ name: String, _ value: String, on url: URL) throws {
        let status = value.withCString { setxattr(url.path, name, $0, strlen($0), 0, XATTR_NOFOLLOW) }
        try #require(status == 0, "setxattr \(name): errno \(errno)")
    }

    private static func has(_ name: String, _ url: URL) -> Bool {
        getxattr(url.path, name, nil, 0, 0, XATTR_NOFOLLOW) >= 0
    }

    /// `Sparkle.framework/Updater.app`, with a sibling tool, all marked as a
    /// copy dragged from a downloaded DMG is.
    private static func framework() throws -> (root: URL, app: URL, binary: URL, sibling: URL) {
        let fm = FileManager.default
        let root = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("update-helper-\(UUID().uuidString)", isDirectory: true)
        let app = root.appendingPathComponent("Updater.app", isDirectory: true)
        let macOS = app.appendingPathComponent("Contents/MacOS", isDirectory: true)
        try fm.createDirectory(at: macOS, withIntermediateDirectories: true)
        let binary = macOS.appendingPathComponent("Updater")
        let sibling = root.appendingPathComponent("Autoupdate")
        try Data("helper".utf8).write(to: binary)
        try Data("tool".utf8).write(to: sibling)
        for url in [app, app.appendingPathComponent("Contents"), macOS, binary, sibling] {
            try set(UpdateHelperQuarantine.attribute, mark, on: url)
        }
        return (root, app, binary, sibling)
    }

    @Test("the mark comes off the helper and everything in it, and nothing else does")
    func clears() throws {
        let f = try Self.framework()
        defer { try? FileManager.default.removeItem(at: f.root) }
        try Self.set("com.example.kept", "1", on: f.binary)

        #expect(UpdateHelperQuarantine.clear(f.app) == .init(cleared: 4, firstError: nil))
        #expect(!Self.has(UpdateHelperQuarantine.attribute, f.app))
        #expect(!Self.has(UpdateHelperQuarantine.attribute, f.binary))
        #expect(Self.has("com.example.kept", f.binary))
        #expect(Self.has(UpdateHelperQuarantine.attribute, f.sibling))
        #expect(try Data(contentsOf: f.binary) == Data("helper".utf8))
        // An updated Pacer, or the next launch: nothing to do.
        #expect(UpdateHelperQuarantine.clear(f.app) == .init())
    }

    @Test("a link inside the helper is not followed out of it")
    func links() throws {
        let f = try Self.framework()
        defer { try? FileManager.default.removeItem(at: f.root) }
        try FileManager.default.createSymbolicLink(
            at: f.app.appendingPathComponent("Contents/link"), withDestinationURL: f.sibling)

        #expect(UpdateHelperQuarantine.clear(f.app).cleared == 4)
        #expect(Self.has(UpdateHelperQuarantine.attribute, f.sibling))
    }

    @Test("a file it may not change is reported, and the rest is still cleared")
    func refused() throws {
        let f = try Self.framework()
        defer {
            chmod(f.binary.path, 0o644)
            try? FileManager.default.removeItem(at: f.root)
        }
        chmod(f.binary.path, 0o444)

        #expect(UpdateHelperQuarantine.clear(f.app) == .init(cleared: 3, firstError: EACCES))
    }

    @Test("no helper, nothing to do")
    func missing() {
        let nowhere = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("no-such-Updater.app")
        #expect(UpdateHelperQuarantine.clear(nowhere) == .init())
    }
}
