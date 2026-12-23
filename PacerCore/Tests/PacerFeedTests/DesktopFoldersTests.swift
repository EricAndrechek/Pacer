import Foundation
import PacerClient
import Testing
@testable import PacerFeed

/// The setting `desktop.folders` as Settings writes it: whole paths, in their order, and other
/// fields kept.
@Suite("Desktop folders")
struct DesktopFoldersTests {
    @Test("a typed path is a whole one, and ~ is the home folder")
    func typedPaths() {
        let home = NSHomeDirectory()
        #expect(DesktopFolders.path(typed: "  ~/ClaudeWork ") == home + "/ClaudeWork")
        #expect(DesktopFolders.path(typed: "/w/Claude-Acme/") == "/w/Claude-Acme")
        #expect(DesktopFolders.path(typed: "/") == "/")
        #expect(DesktopFolders.path(typed: "Claude-Acme") == nil)
        #expect(DesktopFolders.path(typed: "   ") == nil)
    }

    @Test("adding keeps the others and their order, once each")
    func adding() {
        let one = DesktopFolders.adding("/w/a", to: nil)
        #expect(DesktopFolders.folders(one) == ["/w/a"])
        let two = DesktopFolders.adding("/w/b", to: one)
        #expect(DesktopFolders.folders(two) == ["/w/a", "/w/b"])
        #expect(DesktopFolders.adding("/w/a", to: two) == two)
    }

    @Test("taking the last one out takes the setting away")
    func removing() {
        let two = DesktopFolders.value(["/w/a", "/w/b"], keeping: nil)
        #expect(DesktopFolders.folders(DesktopFolders.removing("/w/a", from: two)) == ["/w/b"])
        #expect(DesktopFolders.removing("/w/b", from: DesktopFolders.removing("/w/a", from: two)) == nil)
    }

    @Test("fields this app does not know are kept")
    func otherFields() {
        let said = JSON.object(["folders": .texts(["/w/a"]), "later": .bool(true)])
        let changed = DesktopFolders.adding("/w/b", to: said)
        #expect(changed?["later"]?.bool == true)
        #expect(DesktopFolders.folders(changed) == ["/w/a", "/w/b"])
    }
}
