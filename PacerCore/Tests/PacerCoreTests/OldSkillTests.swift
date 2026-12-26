import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

/// In a `.claude` of their own.
@Suite("The skill of 0.9")
struct OldSkillTests {
    let claude = URL(filePath: TestSandbox.path).appending(path: "old-skill-\(UUID().uuidString)/.claude")
    var copy: URL { claude.appending(path: "skills/pacer") }
    var skill: OldSkill { OldSkill(claude: claude) }

    private func write(_ text: String, to name: String) throws {
        let file = claude.appending(path: name)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: file)
    }

    private func install() throws {
        try write("---", to: "skills/pacer/SKILL.md")
        try write("pacing", to: "skills/pacer/docs/pacing.md")
        try write(#"{"version":"0.9.23 (1)","files":{"SKILL.md":"0","docs/pacing.md":"0","../../settings.json":"0"}}"#,
                  to: "skills/pacer/.pacer-install.json")
    }

    private func link(to target: String) throws {
        try FileManager.default.createSymbolicLink(atPath: copy.appending(path: "pacer").path, withDestinationPath: target)
    }

    @Test func aSkillOfTheirOwnIsNotPacers() throws {
        #expect(!skill.isThere)
        try write("---", to: "skills/pacer/SKILL.md")
        #expect(!skill.isThere)
        try install()
        #expect(skill.isThere)
    }

    @Test func thePluginFromGitHubCountsWhereItIsOn() throws {
        try write(#"{"enabledPlugins":{"pacer@pacer":false}}"#, to: "settings.json")
        #expect(!skill.isThere)
        try write(#"{"enabledPlugins":{"pacer@pacer":true}}"#, to: "settings.json")
        #expect(skill.isThere && !skill.hasCopy)
        try write("not JSON", to: "settings.json")
        #expect(!skill.isThere)
    }

    @Test func itsCommandFollowsTheApp() throws {
        try install()
        try write("#!/bin/sh", to: "Pacer.app/Contents/MacOS/pacer-gate")
        let program = claude.appending(path: "Pacer.app/Contents/MacOS/pacer-gate")
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: program.path)
        func target() throws -> String {
            try FileManager.default.destinationOfSymbolicLink(atPath: copy.appending(path: "pacer").path)
        }
        try link(to: "/Applications/Pacer.app/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer")
        try skill.follow(program)
        #expect(try target() == program.path)
        // An earlier build's link to the whole program moves over to the gate.
        try FileManager.default.removeItem(at: copy.appending(path: "pacer"))
        try link(to: "/Applications/Pacer.app/Contents/MacOS/pacerd")
        try skill.follow(program)
        #expect(try target() == program.path)
        // An app moved: the link to its gate follows.
        try FileManager.default.removeItem(at: copy.appending(path: "pacer"))
        try link(to: "/Applications/Old.app/Contents/MacOS/pacer-gate")
        try skill.follow(program)
        #expect(try target() == program.path)
        // Somebody's own.
        try FileManager.default.removeItem(at: copy.appending(path: "pacer"))
        try link(to: "/usr/local/bin/something")
        try skill.follow(program)
        #expect(try target() == "/usr/local/bin/something")
    }

    @Test func onlyWhatPacerPutThereGoes() throws {
        try install()
        try link(to: "/Applications/Pacer.app/Contents/MacOS/pacerd")
        try write("{}", to: "settings.json")
        try write("mine", to: "skills/pacer/notes.md")
        try skill.removeCopy()
        #expect(!skill.hasCopy)
        #expect(FileManager.default.fileExists(atPath: copy.appending(path: "notes.md").path))
        #expect(!FileManager.default.fileExists(atPath: copy.appending(path: "SKILL.md").path))
        #expect(FileManager.default.fileExists(atPath: claude.appending(path: "settings.json").path))
    }

    @Test func anEmptyFolderGoesToo() throws {
        try write("---", to: "skills/pacer/SKILL.md")
        try write(#"{"version":"0.9.23 (1)","files":{"SKILL.md":"0"}}"#, to: "skills/pacer/.pacer-install.json")
        try skill.removeCopy()
        #expect(!FileManager.default.fileExists(atPath: copy.path))
    }
}
