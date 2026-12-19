import Foundation
import Testing
@testable import PacerCore

/// The parts of the Sparkle setup a release cannot repair afterwards (#602): a
/// Mac whose updater does not start stays on that build for good, and an
/// end-to-end check against another Sparkle than the one shipped proves nothing.
@Suite("Sparkle configuration")
struct SparkleConfigTests {

    /// The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
    static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    private static func text(_ path: String) throws -> String {
        try String(contentsOf: repo.appendingPathComponent(path), encoding: .utf8)
    }

    private static func plist(_ path: String) throws -> [String: Any] {
        let data = try Data(contentsOf: repo.appendingPathComponent(path))
        return try #require(try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
    }

    /// The `exactVersion:` that follows Sparkle's url in an XcodeGen spec.
    private static func pin(_ path: String) throws -> String {
        let lines = try text(path).split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        let url = try #require(lines.firstIndex(of: "url: https://github.com/sparkle-project/Sparkle"))
        let pin = try #require(lines[url...].first { $0.hasPrefix("exactVersion:") })
        return pin.dropFirst("exactVersion:".count).trimmingCharacters(in: .whitespaces)
    }

    @Test func theAppTheUpdateCheckAndTheResolvedFileNameOneSparkle() throws {
        struct Resolved: Decodable {
            struct Pin: Decodable {
                struct State: Decodable { let version: String? }
                let identity: String
                let state: State
            }
            let pins: [Pin]
        }
        let app = try Self.pin("project.yml")
        #expect(try Self.pin("UpdateE2E/project.yml") == app)
        let resolved = try JSONDecoder().decode(Resolved.self, from: Data(try Self.text("Package.resolved").utf8))
        #expect(resolved.pins.first { $0.identity == "sparkle" }?.state.version == app)
    }

    /// Every `SU…:` line of project.yml, as XcodeGen writes it into App/Info.plist.
    private static func sparkleKeysInProjectYml() throws -> [String: String] {
        var keys: [String: String] = [:]
        for line in try text("project.yml").split(separator: "\n") {
            let line = line.trimmingCharacters(in: .whitespaces)
            guard line.hasPrefix("SU"), let colon = line.firstIndex(of: ":") else { continue }
            let key = String(line[..<colon])
            guard key.allSatisfy({ $0.isLetter }) else { continue }
            var value = String(line[line.index(after: colon)...])
            if let comment = value.range(of: " #") { value = String(value[..<comment.lowerBound]) }
            value = value.trimmingCharacters(in: CharacterSet(charactersIn: " \"'"))
            #expect(keys.updateValue(value, forKey: key) == nil, "\(key) is in project.yml twice")
        }
        return keys
    }

    private static func isBoolean(_ value: Any) -> Bool {
        CFGetTypeID(value as CFTypeRef) == CFBooleanGetTypeID()
    }

    /// A release regenerates App/Info.plist from project.yml, so a key added to
    /// project.yml alone ships while the checks below read the checked-in plist
    /// and pass. The two must hold the same Sparkle keys and values.
    @Test func projectYmlAndInfoPlistHoldTheSameSparkleKeys() throws {
        let fromYml = try Self.sparkleKeysInProjectYml()
        var fromPlist: [String: String] = [:]
        for (key, value) in try Self.plist("App/Info.plist") where key.hasPrefix("SU") {
            fromPlist[key] = Self.isBoolean(value) ? ((value as? Bool) == true ? "true" : "false") : "\(value)"
        }
        #expect(fromYml["SUFeedURL"] != nil)
        #expect(fromYml == fromPlist)
    }

    /// Pacer starts Sparkle only when this team signed it (#679). A release
    /// signed by any other would never update again, so the app and the check
    /// every published release goes through must name one team.
    @Test func releasesAreSignedByTheTeamThatGetsUpdates() throws {
        let teams = try Self.text("bin/ship.sh").matches(of: /subject\.OU\] = "([A-Z0-9]+)"/).map { String($0.1) }
        #expect(!teams.isEmpty)
        #expect(Set(teams) == [UpdateEligibility.releaseTeam])
    }

    /// Sparkle does not start the updater without a valid key either.
    @Test func theUpdateKeyIsAnEd25519PublicKey() throws {
        let key = try #require(try Self.plist("App/Info.plist")["SUPublicEDKey"] as? String)
        #expect(Data(base64Encoded: key)?.count == 32)
    }

    /// Sparkle 2.11 refuses to start the updater when one of these keys is set
    /// without its partner (`SPUUpdater.m:375-399`). And Pacer never ships an
    /// installer package, so neither app accepts one.
    @Test(arguments: ["App/Info.plist", "UpdateE2E/Info.plist"])
    func theUpdaterStartsAndTakesNoPackages(path: String) throws {
        let plist = try Self.plist(path)
        // Sparkle reads the string "NO" as false, where `as? Bool` gives nil and
        // would skip the checks below: a switch is a boolean, never a string.
        let strings = Set(plist.filter { $0.key.hasPrefix("SU") && $0.value is String }.keys)
        #expect(strings.isSubset(of: ["SUFeedURL", "SUPublicEDKey"]))
        func flag(_ key: String) -> Bool? { plist[key] as? Bool }
        #expect(flag("SUAllowsPackageUpdates") == false)
        if flag("SUAllowsKeyRotationBeforeExtraction") == false {
            #expect(flag("SUVerifyUpdateBeforeExtraction") == true)
        }
        if flag("SURequireFeedBundleIdentifier") == true {
            #expect(flag("SURequireSignedFeed") == true)
        }
        if flag("SURequireSignedFeed") == true {
            #expect(flag("SUVerifyUpdateBeforeExtraction") == true)
        }
    }
}
