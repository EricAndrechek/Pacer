import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

/// What agents start Pacer with, in folders of these tests' own.
@Suite("What agents have of Pacer")
struct AgentFilesTests {
    private let root: URL
    private let files = FileManager.default

    init() throws {
        root = TestSandbox.root.appending(path: "agents-\(UUID().uuidString)")
        try files.createDirectory(at: root, withIntermediateDirectories: true)
    }

    private func write(_ text: String, _ path: String, mode: Int = 0o644) throws {
        let file = root.appending(path: path)
        try files.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: file)
        try files.setAttributes([.posixPermissions: mode], ofItemAtPath: file.path)
    }

    private func read(_ path: String) -> String? {
        try? String(contentsOf: root.appending(path: path), encoding: .utf8)
    }

    // MARK: - The link

    private func link(to app: String) throws -> ProgramLink {
        try write("#!/bin/sh\n", "\(app)/Contents/MacOS/pacerd", mode: 0o755)
        return ProgramLink(program: root.appending(path: "\(app)/Contents/MacOS/pacerd"),
                           link: root.appending(path: "Pacer/bin/pacer"))
    }

    private var target: String? {
        try? files.destinationOfSymbolicLink(atPath: root.appending(path: "Pacer/bin/pacer").path)
    }

    private var gateTarget: String? {
        try? files.destinationOfSymbolicLink(atPath: root.appending(path: "Pacer/bin/pacer-gate").path)
    }

    @Test func theLinkFollowsTheApp() throws {
        let first = try link(to: "One.app")
        #expect(try first.keep())
        #expect(target == first.program.path)
        #expect(try first.keep() == false)

        let moved = try link(to: "Two.app")
        try files.removeItem(at: root.appending(path: "One.app"))
        #expect(try moved.keep())
        #expect(target == moved.program.path)
        #expect(try files.contentsOfDirectory(atPath: root.appending(path: "Pacer/bin").path) == ["pacer"])
    }

    @Test func theGateIsLinkedBesideIt() throws {
        let new = try link(to: "One.app")
        // An app without a gate leaves none.
        #expect(try new.keep())
        #expect(gateTarget == nil)
        try write("#!/bin/sh\n", "One.app/Contents/MacOS/pacer-gate", mode: 0o755)
        #expect(try new.keep())
        #expect(gateTarget == root.appending(path: "One.app/Contents/MacOS/pacer-gate").path)
        #expect(try new.keep() == false)
        // Moved: both follow.
        let moved = try link(to: "Two.app")
        try write("#!/bin/sh\n", "Two.app/Contents/MacOS/pacer-gate", mode: 0o755)
        #expect(try moved.keep())
        #expect(target == moved.program.path)
        #expect(gateTarget == root.appending(path: "Two.app/Contents/MacOS/pacer-gate").path)
        #expect(BackgroundAgent.gatePath == "Contents/MacOS/pacer-gate")
    }

    @Test func aGateOfTheirOwnStays() throws {
        try write("theirs", "Pacer/bin/pacer-gate")
        try write("#!/bin/sh\n", "One.app/Contents/MacOS/pacer-gate", mode: 0o755)
        #expect(try link(to: "One.app").keep())
        #expect(read("Pacer/bin/pacer-gate") == "theirs")
    }

    @Test func theLinkOfAnOlderPacerIsTakenOver() throws {
        try write("", "Old.app/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer", mode: 0o755)
        try files.createDirectory(at: root.appending(path: "Pacer/bin"), withIntermediateDirectories: true)
        try files.createSymbolicLink(
            at: root.appending(path: "Pacer/bin/pacer"),
            withDestinationURL: root.appending(path: "Old.app/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer"))
        let new = try link(to: "Pacer.app")
        #expect(try new.keep())
        #expect(target == new.program.path)
    }

    @Test func theLinkNeverLeadsToNothing() throws {
        let gone = ProgramLink(program: root.appending(path: "None.app/Contents/MacOS/pacerd"),
                               link: root.appending(path: "Pacer/bin/pacer"))
        #expect(try gone.keep() == false)
        #expect(target == nil)
        // macOS's own folder for an app that was never moved out of its download.
        #expect(try link(to: "AppTranslocation/1/d/Pacer.app").keep() == false)
        #expect(target == nil)
    }

    @Test func aProgramOfTheirOwnStays() throws {
        try write("theirs", "Pacer/bin/pacer")
        #expect(try link(to: "One.app").keep() == false)
        #expect(read("Pacer/bin/pacer") == "theirs")
    }

    // MARK: - The copy of the skill

    /// As 0.9 left it, whose record has the hash of each file.
    private func unchangedCopy() throws -> SkillCopy {
        let guarding = "#!/bin/sh\n# guard\n"
        try write("old skill", "copy/SKILL.md")
        try write("old rule", "copy/pacing.md")
        try write(guarding, "copy/pace-guard.sh", mode: 0o755)
        try write("""
        {"version": "0.9.23 (1)", "files": {
          "SKILL.md": "\(Self.sha256("old skill"))",
          "pacing.md": "\(Self.sha256("old rule"))",
          "pace-guard.sh": "\(Self.sha256(guarding))"}}
        """, "copy/.pacer-install.json")
        try files.createSymbolicLink(at: root.appending(path: "copy/pacer"),
                                     withDestinationURL: URL(filePath: "/Applications/Pacer.app/Contents/MacOS/pacerd"))
        try write("new skill", "app/SKILL.md")
        try write("new rule", "app/pacing.md")
        try write("numbers", "app/reference.md")
        try write("#!/bin/sh\n", "app/pacer", mode: 0o755)
        return SkillCopy(source: root.appending(path: "app"), copy: root.appending(path: "copy"), version: "1.0.0")
    }

    private static func sha256(_ text: String) -> String {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/shasum")
        process.arguments = ["-a", "256"]
        let (input, output) = (Pipe(), Pipe())
        process.standardInput = input
        process.standardOutput = output
        try? process.run()
        input.fileHandleForWriting.write(Data(text.utf8))
        try? input.fileHandleForWriting.close()
        let said = output.fileHandleForReading.readDataToEndOfFile()
        return String(decoding: said.prefix(64), as: UTF8.self)
    }

    @Test func aCopyNobodyChangedIsRenewed() throws {
        let copy = try unchangedCopy()
        #expect(try copy.renew())
        #expect(read("copy/SKILL.md") == "new skill")
        #expect(read("copy/pacing.md") == "new rule")
        #expect(read("copy/reference.md") == "numbers")
        // A script of theirs can start it.
        #expect(read("copy/pace-guard.sh")?.contains("guard") == true)
        // Not the script that a plugin needs.
        let program = root.appending(path: "copy/pacer").path
        #expect(try files.destinationOfSymbolicLink(atPath: program).hasSuffix("MacOS/pacerd"))
        // All four are Pacer's still, for whoever takes the copy away.
        let record = try JSONSerialization.jsonObject(with: Data((read("copy/.pacer-install.json") ?? "").utf8))
        let known = (record as? [String: Any])?["files"] as? [String: String]
        #expect(known?.keys.sorted() == ["SKILL.md", "pace-guard.sh", "pacing.md", "reference.md"])
        #expect(try copy.renew() == false)
    }

    @Test func aCopyThatSomebodyChangedIsTheirs() throws {
        let copy = try unchangedCopy()
        try write("their rule", "copy/pacing.md")
        #expect(try copy.renew() == false)
        #expect(read("copy/SKILL.md") == "old skill")
        #expect(read("copy/pacing.md") == "their rule")
    }

    @Test func aFileOfTheirsWithANameOfOursStays() throws {
        let copy = try unchangedCopy()
        try write("their notes", "copy/reference.md")
        #expect(try copy.renew() == false)
        #expect(read("copy/reference.md") == "their notes")
    }

    /// Ended between the texts and the record.
    @Test func aRenewalThatWasCutShortIsFinished() throws {
        let copy = try unchangedCopy()
        try write("new skill", "copy/SKILL.md")
        #expect(try copy.renew())
        #expect(read("copy/pacing.md") == "new rule")
    }

    @Test func aSkillThatIsNotPacersIsLeftAlone() throws {
        let copy = try unchangedCopy()
        try files.removeItem(at: root.appending(path: "copy/.pacer-install.json"))
        #expect(try copy.renew() == false)
        try files.removeItem(at: root.appending(path: "copy"))
        #expect(try copy.renew() == false)
        #expect(!files.fileExists(atPath: root.appending(path: "copy").path))
    }
}
