import Foundation
import Testing
@testable import PacerCore

/// Where the app reads its update feed from 0.9.4: the
/// site's own static file (site/public/ on main, written by the release
/// workflow through bin/publish-feeds.sh, served at pacer.andrechek.com). A
/// build pointed anywhere else is stranded the day that place stops getting
/// releases, and only an update could move it back, so the location is pinned
/// here and in `bin/ship.sh self-test`.
@Suite("Feed location")
struct FeedLocationTests {

    static let site = "pacer.andrechek.com"
    /// The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
    static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    /// project.yml generates Info.plist (XcodeGen), and the checked-in plist is
    /// what a build without a regenerate uses: the two must name one feed.
    @Test func infoPlistAndProjectYmlNameTheSameSiteFeed() throws {
        let plistData = try Data(contentsOf: Self.repo.appendingPathComponent("App/Info.plist"))
        let plist = try #require(
            try PropertyListSerialization.propertyList(from: plistData, format: nil) as? [String: Any])
        let fromPlist = try #require(plist["SUFeedURL"] as? String)

        let yml = try String(contentsOf: Self.repo.appendingPathComponent("project.yml"), encoding: .utf8)
        let lines = yml.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        let feedLines = lines.filter { $0.hasPrefix("SUFeedURL:") }
        #expect(feedLines.count == 1)
        let fromYml = try #require(feedLines.first).dropFirst("SUFeedURL:".count)
            .trimmingCharacters(in: .whitespaces)

        #expect(fromPlist == fromYml)
        let url = try #require(URL(string: fromPlist))
        #expect(url.scheme == "https")
        #expect(url.host == Self.site)
        #expect(url.path == "/appcast.xml")
    }

    /// What the app fetches is a file of the site, not a Worker route.
    @Test func theFeedIsInTheSitesPublicDirectory() {
        let feed = Self.repo.appendingPathComponent("site/public/appcast.xml")
        #expect(FileManager.default.fileExists(atPath: feed.path))
    }
}
