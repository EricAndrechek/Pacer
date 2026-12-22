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

    @Test("heights are kept between runs, by name and width")
    func keptBetweenRuns() {
        let store = defaults.make()
        let before = CardHeights(store: store)
        before.keep(300, of: "weekly", width: 800)
        before.save()

        let after = CardHeights(store: store)
        #expect(after.height(of: "weekly", width: 800) == 300)
        // Before the first layout the width is not known yet: the window is mostly as wide as it was.
        #expect(after.height(of: "weekly", width: nil) == 300)
        #expect(after.height(of: "weekly", width: 600) == nil)
        #expect(after.height(of: "month", width: 800) == nil)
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
        #expect(heights.height(of: "other", width: 400).map { abs($0 - answered) < 0.5 } == true)
    }

    @Test("a height kept at another width is not held")
    func anotherWidthIsNotHeld() {
        let heights = CardHeights(store: defaults.make())
        heights.keep(300, of: "card", width: 600)
        let natural = Self.height(of: Self.card, width: 400)

        let waiting = Self.height(of: Self.card.holdsHeight("card", while: true, heights: heights), width: 400)
        #expect(abs(waiting - natural) < 0.5)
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
