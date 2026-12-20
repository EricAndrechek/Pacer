import Foundation
import Testing

/// The licence notices that go with every copy of the app (#774). Sentry's and Sparkle's are
/// committed word for word at the versions that project.yml pins, so raising a pin has to
/// come with a look at the licence of the new version; the engine's are `core/licenses.txt`,
/// which `cargo xtask check` keeps current.
@Suite("Licence notices")
struct LicenseNoticeTests {

    /// The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
    private static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    private static func text(_ path: String) throws -> String {
        try String(contentsOf: repo.appendingPathComponent(path), encoding: .utf8)
    }

    /// The `exactVersion:` that follows a package's url in project.yml.
    private static func pin(of url: String) throws -> String {
        let lines = try text("project.yml").split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        let at = try #require(lines.firstIndex(of: "url: \(url)"))
        let pin = try #require(lines[at...].first { $0.hasPrefix("exactVersion:") })
        return pin.dropFirst("exactVersion:".count).trimmingCharacters(in: .whitespaces)
    }

    /// The version in the line of ours above a library's licence: `Sentry 9.36.1 (https://…`.
    private static func noted(_ library: String) throws -> String {
        let line = try text("App/Licenses/Libraries.txt").split(separator: "\n")
            .first { $0.hasPrefix("\(library) ") && $0.contains(" (https://") }
        let words = try #require(line).split(separator: " ")
        return String(words[1])
    }

    @Test func theCommittedLicencesAreOfTheVersionsThatArePinned() throws {
        #expect(try Self.noted("Sentry") == Self.pin(of: "https://github.com/getsentry/sentry-cocoa"))
        #expect(try Self.noted("Sparkle") == Self.pin(of: "https://github.com/sparkle-project/Sparkle"))
    }

    @Test func eachLibraryHasItsLicenceTextAndTheLineOfOursAboveIt() throws {
        let libraries = try Self.text("App/Licenses/Libraries.txt")
        #expect(libraries.contains("Permission is hereby granted, free of charge"))
        // Sparkle's file holds the licences of what is in it, too: all of them stay.
        for holder in ["Andy Matuschak", "Kornel Lesiński", "Big Nerd Ranch"] {
            #expect(libraries.contains(holder), "\(holder)")
        }
        #expect(libraries.contains("Copyright (c) 2015 Sentry"))
    }

    @Test func theBundleGetsBothTextsAndTheEnginesIsTheOneTheProgramPrints() throws {
        let project = try Self.text("project.yml")
        #expect(project.contains("path: App/Licenses/Libraries.txt"))
        #expect(project.contains("path: core/licenses.txt"))
        let engine = try Self.text("core/licenses.txt")
        #expect(engine.hasPrefix("These are the licences of what is built into Pacer's programs"))
        #expect(engine.contains("Rust standard library"))
    }
}
