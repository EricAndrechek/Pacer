import AppKit
import SwiftUI
import Testing
@testable import PacerUI

/// A card waiting for its first answer of a run is as tall as it last was (`holdsHeight`), so the
/// Dashboard does not grow under the reader within a second of every launch.
///
/// Laid out off-screen, in an `NSHostingView` that is never put in a window.
@MainActor
@Suite("Held card heights", .serialized)
struct HeldHeightTests {
    private let defaults = TestDefaultsBag()

    @Test("heights are kept between runs, by name")
    func keptBetweenRuns() {
        let store = defaults.make()
        let before = CardHeights(store: store)
        before.keep(300, of: "weekly", width: 800)
        before.save()

        let after = CardHeights(store: store)
        #expect(after.height(of: "weekly") == 300)
        #expect(after.height(of: "month") == nil)
    }

    @Test("a picture run waits at what the app kept, and keeps nothing for it")
    func aPictureRunKeepsNothing() {
        let store = defaults.make()
        let app = CardHeights(store: store)
        app.keep(1660, of: "pace", width: 866)
        app.save()

        let picture = CardHeights(store: store, saves: false)
        #expect(picture.height(of: "pace") == 1660)
        picture.keep(1108, of: "pace", width: 716)
        picture.save()
        // In its own run it holds at what it laid out.
        #expect(picture.height(of: "pace") == 1108)
        #expect(CardHeights(store: store).height(of: "pace") == 1660)
    }

    @Test("a waiting card is as tall as it was, and one with its answer as tall as it is")
    func waitingCardKeepsItsHeight() {
        let heights = CardHeights(store: defaults.make())
        heights.keep(300, of: "card", width: 400)

        let waiting = Self.height(of: Self.card.holdsHeight("card", while: true, heights: heights), width: 400)
        #expect(abs(waiting - 300) < 0.5)

        let answered = Self.height(of: Self.card.holdsHeight("other", while: false, heights: heights), width: 400)
        #expect(answered < 150)
        // And what it then is, is what the next run waits at.
        #expect(heights.height(of: "other").map { abs($0 - answered) < 0.5 } == true)
    }

    /// A window's first layout comes at a passing width, 146 points for cards kept at 866 on
    /// 2026-12-23: a height held only at its own width was dropped right then.
    @Test("a height kept at another width is held all the same")
    func anotherWidthIsHeld() {
        let heights = CardHeights(store: defaults.make())
        heights.keep(300, of: "card", width: 866)
        let natural = Self.height(of: Self.card, width: 146)
        #expect(natural < 300)

        let waiting = Self.height(of: Self.card.holdsHeight("card", while: true, heights: heights), width: 146)
        #expect(abs(waiting - 300) < 0.5)
    }

    @Test("a card inside a waiting card does not take its height")
    func innerCardIsItsOwnHeight() {
        let heights = CardHeights(store: defaults.make())
        heights.keep(300, of: "outer", width: 400)
        let log = Log()
        let nested = PacerCard("Outer") {
            Self.card.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { log.inner = $0 }
        }
        let outer = Self.height(of: nested.holdsHeight("outer", while: true, heights: heights), width: 400)
        #expect(abs(outer - 300) < 0.5)
        #expect(log.inner > 0 && log.inner < 150)
    }

    // MARK: - Harness

    final class Log { var inner: CGFloat = 0 }

    /// A card as the Dashboard's look before their answers: a title and a line.
    static var card: some View {
        PacerCard("Today by model") { Text("No usage logged today yet.").font(.callout) }
    }

    static func height(of view: some View, width: CGFloat) -> CGFloat {
        let host = NSHostingView(rootView: view.frame(width: width))
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        for _ in 0..<3 {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        return host.fittingSize.height
    }
}
