import Foundation
import Testing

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

    /// Sparkle 2.11 refuses to start the updater when one of these keys is set
    /// without its partner (`SPUUpdater.m:375-399`). And Pacer never ships an installer package, so
    /// neither app accepts one.
    @Test(arguments: ["App/Info.plist", "UpdateE2E/Info.plist"])
    func theUpdaterStartsAndTakesNoPackages(path: String) throws {
        let plist = try Self.plist(path)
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
