import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

/// `pacer` where a terminal finds it. Every folder is made up, and what would ask for a password
/// runs as the test itself, so nothing here goes near /usr/local/bin.
@Suite struct CommandLinkTests {
    private let files = FileManager.default
    /// With a space and a quote, as "Application Support" has the one and a name can have the other.
    private let root = URL(filePath: TestSandbox.path).appending(path: "it's \(UUID().uuidString)")

    private func link(_ app: String = "A") throws -> CommandLink {
        CommandLink(program: try program("\(app)/Pacer.app/Contents/MacOS/pacerd"),
                    own: root.appending(path: "home/Library/Application Support/Pacer/bin/pacer"),
                    shared: root.appending(path: "usr/local/bin/pacer"),
                    homebrew: [root.appending(path: "opt/homebrew/bin/pacer")])
    }

    private func program(_ path: String) throws -> URL {
        let file = root.appending(path: path)
        try files.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try "#!/bin/sh\necho \(path)\n".write(to: file, atomically: true, encoding: .utf8)
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        return file
    }

    private func target(_ link: URL) -> String? { try? files.destinationOfSymbolicLink(atPath: link.path) }

    private func noPassword(_: String) throws { Issue.record("asked for a password") }

    @Test func addsBothLinksAndTakesTheSharedOneBack() throws {
        let link = try link()
        #expect(link.state() == .off)
        try link.add(asRoot: noPassword)
        #expect(link.state() == .on)
        #expect(link.shared.resolvingSymlinksInPath().path == link.program.resolvingSymlinksInPath().path)
        try link.remove(asRoot: noPassword)
        #expect(link.state() == .off)
        // Agents start it by that one.
        #expect(target(link.own) == link.program.path)
    }

    @Test func whereTheFolderIsRootsItAsksOnceAndThatDoesTheSame() throws {
        let link = try link()
        let folder = link.shared.deletingLastPathComponent()
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        try files.setAttributes([.posixPermissions: 0o555], ofItemAtPath: folder.path)
        defer { try? files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.path) }
        #expect(link.needsPassword)

        var asked = 0
        // As root could: for as long as it runs the folder can be written.
        let asRoot: (String) throws -> Void = { line in
            asked += 1
            try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.path)
            let shell = try Process.run(URL(filePath: "/bin/sh"), arguments: ["-c", line])
            shell.waitUntilExit()
            #expect(shell.terminationStatus == 0)
            try files.setAttributes([.posixPermissions: 0o555], ofItemAtPath: folder.path)
        }
        try link.add(asRoot: asRoot)
        #expect(link.state() == .on)
        try link.remove(asRoot: asRoot)
        #expect(link.state() == .off)
        #expect(asked == 2)
    }

    @Test func whoeverSaysNoToThePasswordHasNoLink() throws {
        struct No: Error {}
        let link = try link()
        let folder = link.shared.deletingLastPathComponent()
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        try files.setAttributes([.posixPermissions: 0o555], ofItemAtPath: folder.path)
        defer { try? files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.path) }
        #expect(throws: No.self) { try link.add { _ in throw No() } }
        #expect(link.state() == .off)
    }

    @Test func anAppThatMovedIsFollowedWithoutTheSharedLink() throws {
        try link("A").add(asRoot: noPassword)
        try files.removeItem(at: root.appending(path: "A"))
        let moved = try link("B")
        #expect(moved.state() == .on)
        try ProgramLink(program: moved.program, link: moved.own).keep()
        #expect(target(moved.own) == moved.program.path)
    }

    @Test func homebrewsIsLeftAlone() throws {
        let link = try link()
        let cask = root.appending(path: "opt/homebrew/bin/pacer")
        try files.createDirectory(at: cask.deletingLastPathComponent(), withIntermediateDirectories: true)
        try files.createSymbolicLink(at: cask, withDestinationURL: link.program)
        #expect(link.state() == .homebrew(path: cask.path))
        try link.add(asRoot: noPassword)
        #expect(target(link.shared) == nil)
    }

    private func cask(to target: String) throws -> URL {
        let cask = root.appending(path: "opt/homebrew/bin/pacer")
        try files.createDirectory(at: cask.deletingLastPathComponent(), withIntermediateDirectories: true)
        try files.createSymbolicLink(atPath: cask.path, withDestinationPath: target)
        return cask
    }

    /// The one of 0.9, which the cask links. The app has it as two links of its own.
    @Test func homebrewsByTheOldPathIsHomebrewsToo() throws {
        let link = try link()
        let contents = root.appending(path: "A/Pacer.app/Contents")
        try OldCommandPathTests.make(contents)
        let cask = try cask(to: contents.path + "/Helpers/PacerCLI.app/Contents/MacOS/pacer")
        #expect(link.state() == .homebrew(path: cask.path))
        // It leads to the program, so it stays as Homebrew made it.
        #expect(try !link.mendHomebrews())
        #expect(target(cask)?.hasSuffix("PacerCLI.app/Contents/MacOS/pacer") == true)
    }

    @Test func homebrewsThatLeadsNowhereIsKnownAndMended() throws {
        let link = try link()
        try OldCommandPathTests.make(root.appending(path: "A/Pacer.app/Contents"))
        let cask = try cask(to: "/Nowhere/Pacer.app/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer")
        #expect(link.state() == .homebrew(path: cask.path))
        #expect(try link.mendHomebrews())
        #expect(cask.resolvingSymlinksInPath().path == link.program.resolvingSymlinksInPath().path)
        #expect(try !link.mendHomebrews())
    }

    @Test func aLinkOfSomebodyElsesIsNotTouched() throws {
        let link = try link()
        let cask = try cask(to: "/Nowhere/Cellar/pacer/2.1/bin/pacer")
        #expect(link.state() == .off)
        #expect(try !link.mendHomebrews())
        #expect(target(cask) == "/Nowhere/Cellar/pacer/2.1/bin/pacer")
    }

    @Test func anotherPacerIsNeitherReplacedNorTakenAway() throws {
        let link = try link()
        _ = try program("usr/local/bin/pacer")
        #expect(link.state() == .taken(path: link.shared.path))
        try link.add(asRoot: noPassword)
        try link.remove(asRoot: noPassword)
        #expect(try String(contentsOf: link.shared, encoding: .utf8).contains("echo"))
    }
}
