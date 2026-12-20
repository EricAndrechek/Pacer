import Foundation
import PacerTestSandbox
import Testing

/// What an app's build runs so that Homebrew's link goes on leading to `pacer`.
@Suite struct OldCommandPathTests {
    private static let repo = URL(filePath: #filePath).appending(path: "../../../..").standardizedFileURL
    private static let old = "Helpers/PacerCLI.app/Contents/MacOS/pacer"

    @discardableResult
    private static func run(_ arguments: [String]) throws -> Int32 {
        let script = Process()
        script.executableURL = URL(filePath: "/bin/bash")
        script.arguments = [repo.appending(path: "bin/old-command-path.sh").path] + arguments
        script.standardError = FileHandle.nullDevice
        try script.run()
        script.waitUntilExit()
        return script.terminationStatus
    }

    /// `contents` is an app's, with the engine in it.
    static func make(_ contents: URL) throws {
        #expect(try run([contents.path]) == 0)
    }

    private func app() throws -> URL {
        let contents = URL(filePath: TestSandbox.path).appending(path: "\(UUID().uuidString)/Pacer.app/Contents")
        let engine = contents.appending(path: "MacOS/pacerd")
        try FileManager.default.createDirectory(at: engine.deletingLastPathComponent(), withIntermediateDirectories: true)
        try "#!/bin/sh\necho pacer 1.0.0\n".write(to: engine, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: engine.path)
        return contents
    }

    @Test func theOldPathLeadsToTheEngine() throws {
        let contents = try app()
        #expect(try Self.run(["--check", contents.path]) != 0)
        try Self.make(contents)
        // In a build folder it is there already.
        try Self.make(contents)
        #expect(try Self.run(["--check", contents.path]) == 0)
        let there = contents.appending(path: Self.old).resolvingSymlinksInPath().path
        #expect(there == contents.appending(path: "MacOS/pacerd").resolvingSymlinksInPath().path)
    }

    /// Links alone: what is an app of its own has to be signed, and codesign refuses a folder with
    /// the name of one that has only a link in it.
    @Test func nothingInItIsAFile() throws {
        let contents = try app()
        // What 0.9 had, as in a folder that was built before.
        let before = contents.appending(path: Self.old)
        try FileManager.default.createDirectory(at: before.deletingLastPathComponent(), withIntermediateDirectories: true)
        try "0.9".write(to: before, atomically: true, encoding: .utf8)
        try Self.make(contents)
        let helper = contents.appending(path: "Helpers/PacerCLI.app").path
        #expect(try FileManager.default.destinationOfSymbolicLink(atPath: helper) == "../Resources/command")
    }

    @Test func everyBuildMakesItAndEverySignedAppHasIt() throws {
        func text(_ path: String) throws -> String {
            try String(contentsOf: Self.repo.appending(path: path), encoding: .utf8)
        }
        #expect(try text("project.yml").contains("bin/old-command-path.sh"))
        #expect(try text("bin/sign-app.sh").contains(#"old-command-path.sh" --check"#))
    }
}
