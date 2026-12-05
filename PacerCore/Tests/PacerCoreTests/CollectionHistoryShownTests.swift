import Foundation
import Testing
@testable import PacerCore

/// History's collection lens keeps what it draws on screen while a new read is
/// in flight, and only the newest read for the selected view replaces it
/// (`CollectionHistoryShown`, `CollectionHistoryReads`).
///
/// `Lens` drives the two exactly as `HistoryCards` does: `select` is the body
/// plus the start of its `.task(id:)`, `land` the end of that task.
@Suite struct CollectionHistoryShownTests {

    private static func view(_ collection: String, account: String? = nil,
                             since: String? = "2025-11-01") -> CollectionHistoryData.Key {
        .init(collectionId: collection, accountId: account, since: since)
    }

    private static func read(_ view: CollectionHistoryData.Key) -> CollectionHistoryData {
        CollectionHistoryData(key: view, members: [], rows: [], sessions: [], projectDays: [])
    }

    private struct Lens {
        var shown = CollectionHistoryShown.fresh(kept: nil)
        var reads = CollectionHistoryReads()
        /// What the body would draw for the current selection.
        private(set) var selected = CollectionHistoryData.Key(collectionId: "", accountId: nil, since: nil)

        init(kept: CollectionHistoryData? = nil) { shown = .fresh(kept: kept) }

        var drawn: CollectionHistoryShown.Drawn { shown.drawn(selected: selected) }

        /// Pick `view`, as a chip click (or a write) moves the task's key.
        /// Returns the ticket of the read it starts, if it starts one.
        mutating func select(_ view: CollectionHistoryData.Key, writes: UInt64 = 0)
            -> CollectionHistoryReads.Ticket? {
            selected = view
            let key = CollectionHistoryReadKey(view: view, writes: view.collectionId.isEmpty ? 0 : writes)
            if let drawnNow = shown.recordingDrawn(view) { shown = drawnNow }
            guard let ticket = reads.begin(key) else { return nil }
            // All reads nothing: it lands at once.
            if key.isAll { land(ticket) }
            return ticket
        }

        struct NothingToRead: Error {}

        /// `select`, for a pick that must start a read.
        mutating func start(_ view: CollectionHistoryData.Key, writes: UInt64 = 0) throws
            -> CollectionHistoryReads.Ticket {
            guard let ticket = select(view, writes: writes) else { throw NothingToRead() }
            return ticket
        }

        /// The read for `ticket` came back. True when it was drawn.
        @discardableResult
        mutating func land(_ ticket: CollectionHistoryReads.Ticket) -> Bool {
            let data = ticket.key.isAll ? nil : CollectionHistoryShownTests.read(ticket.key.view)
            guard let next = reads.land(ticket, data, over: shown) else { return false }
            shown = next
            return true
        }
    }

    /// The collection whose rows the cards draw, "" for All, nil for the placeholder.
    private static func drawnCollection(_ drawn: CollectionHistoryShown.Drawn) -> String? {
        switch drawn {
        case .placeholder: return nil
        case .all: return ""
        case .collection(let data): return data.key.collectionId
        }
    }

    // The macros take their argument as a closure, which cannot mutate the
    // lens: each step runs first, and its result is checked after (`start`
    // throws where a read must begin).

    @Test func switchingFromAllKeepsAllsCardsUntilTheCollectionLands() throws {
        var lens = Lens()
        let all = lens.select(Self.view(""))
        #expect(all != nil)
        #expect(Self.drawnCollection(lens.drawn) == "")

        let ticket = try lens.start(Self.view("a"))
        // In flight: All's cards stay, never the placeholder.
        #expect(Self.drawnCollection(lens.drawn) == "")
        let landed = lens.land(ticket)
        #expect(landed)
        #expect(Self.drawnCollection(lens.drawn) == "a")
    }

    @Test func switchingBetweenCollectionsKeepsTheOldRowsUntilTheNewOnesLand() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        lens.land(a)

        let b = try lens.start(Self.view("b"))
        #expect(Self.drawnCollection(lens.drawn) == "a")
        let landed = lens.land(b)
        #expect(landed)
        #expect(Self.drawnCollection(lens.drawn) == "b")
    }

    @Test func aReadForACollectionLeftBehindNeverReplacesTheNewOne() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        let b = try lens.start(Self.view("b"))

        // A lands after the switch to B: dropped, All stays.
        let aLanded = lens.land(a)
        #expect(!aLanded)
        #expect(Self.drawnCollection(lens.drawn) == "")
        let bLanded = lens.land(b)
        #expect(bLanded)
        #expect(Self.drawnCollection(lens.drawn) == "b")
    }

    @Test func backToTheFirstCollectionDropsTheOneLeftBetween() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        let b = try lens.start(Self.view("b"))
        let again = lens.select(Self.view("a"))
        #expect(again != nil)

        // Back on A. B's read is another collection's: dropped.
        let bLanded = lens.land(b)
        #expect(!bLanded)
        // The first A read is A's data: drawn while the second is in flight.
        let aLanded = lens.land(a)
        #expect(aLanded)
        #expect(Self.drawnCollection(lens.drawn) == "a")
    }

    @Test func backToAllDrawsAllAtOnceAndDropsTheReadInFlight() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        lens.land(a)
        let b = try lens.start(Self.view("b"))

        // All needs no read: drawn the moment it is picked.
        _ = lens.select(Self.view(""))
        #expect(Self.drawnCollection(lens.drawn) == "")
        let bLanded = lens.land(b)
        #expect(!bLanded)
        #expect(Self.drawnCollection(lens.drawn) == "")
    }

    @Test func aWriteLandingMidReadStillLetsThatReadDraw() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        // A scan moves the key while the first read runs: the task is cancelled,
        // but its read is still A's, and is drawn rather than dropped.
        let first = try lens.start(Self.view("a"), writes: 1)
        let second = try lens.start(Self.view("a"), writes: 2)
        let firstLanded = lens.land(first)
        #expect(firstLanded)
        #expect(Self.drawnCollection(lens.drawn) == "a")
        let secondLanded = lens.land(second)
        #expect(secondLanded)

        // In the other order the older one is dropped.
        let third = try lens.start(Self.view("a"), writes: 3)
        let fourth = try lens.start(Self.view("a"), writes: 4)
        let fourthLanded = lens.land(fourth)
        let thirdLanded = lens.land(third)
        #expect(fourthLanded)
        #expect(!thirdLanded)
    }

    @Test func anAccountSwitchIsAnotherView() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        lens.land(a)
        let old = try lens.start(Self.view("a", account: "acct-1"), writes: 1)
        let new = try lens.start(Self.view("a", account: "acct-2"), writes: 1)
        // The cards keep A's rows while acct-2's read runs; acct-1's is dropped.
        let oldLanded = lens.land(old)
        #expect(!oldLanded)
        let newLanded = lens.land(new)
        #expect(newLanded)
        guard case .collection(let data) = lens.drawn else { Issue.record("not a collection"); return }
        #expect(data.key.accountId == "acct-2")
    }

    @Test func aKeyAlreadyDrawnReadsNothing() throws {
        var lens = Lens()
        _ = lens.select(Self.view(""))
        let a = try lens.start(Self.view("a"))
        lens.land(a)
        let sameAgain = lens.select(Self.view("a"))
        let toAll = lens.select(Self.view(""))
        let allAgain = lens.select(Self.view(""))
        #expect(sameAgain == nil)
        #expect(toAll != nil)
        #expect(allAgain == nil)
    }

    @Test func aPageOpenedOnACollectionShowsThePlaceholderUntilItsFirstRead() throws {
        var lens = Lens()
        let a = try lens.start(Self.view("a"))
        #expect(Self.drawnCollection(lens.drawn) == nil)
        let landed = lens.land(a)
        #expect(landed)
        #expect(Self.drawnCollection(lens.drawn) == "a")
    }

    @Test func aKeptReadIsDrawnOnlyForTheViewItWasReadFor() {
        let kept = CollectionHistoryShown.fresh(kept: Self.read(Self.view("a")))
        #expect(Self.drawnCollection(kept.drawn(selected: Self.view("a"))) == "a")
        #expect(Self.drawnCollection(kept.drawn(selected: Self.view("b"))) == nil)
        #expect(Self.drawnCollection(kept.drawn(selected: Self.view("a", account: "acct-2"))) == nil)
        #expect(Self.drawnCollection(kept.drawn(selected: Self.view("a", since: nil))) == nil)
        #expect(Self.drawnCollection(kept.drawn(selected: Self.view(""))) == "")
    }

    @Test func aKeptReadOnScreenStaysThroughASwitchBeforeTheFirstReadLands() throws {
        // Back on the tab with A selected: the kept read is drawn at once.
        var lens = Lens(kept: Self.read(Self.view("a")))
        let a = try lens.start(Self.view("a"))
        #expect(Self.drawnCollection(lens.drawn) == "a")

        // Switched to B before A's fresh read landed: A's kept rows stay up.
        let b = try lens.start(Self.view("b"))
        #expect(Self.drawnCollection(lens.drawn) == "a")
        let aLanded = lens.land(a)
        let bLanded = lens.land(b)
        #expect(!aLanded)
        #expect(bLanded)
        #expect(Self.drawnCollection(lens.drawn) == "b")
    }

    @Test func onceAnythingIsDrawnASwitchNeverShowsThePlaceholder() throws {
        // Many interleavings of picks and landings over three collections and
        // All (seeded, so a failure replays): after the first thing drawn, the
        // placeholder never comes back.
        let views = ["", "a", "b", "c"].map { Self.view($0) }
        var lens = Lens()
        var inFlight: [CollectionHistoryReads.Ticket] = []
        var drewSomething = false
        var rng = SplitMix64(seed: 200)
        for step in 0..<2_000 {
            if inFlight.isEmpty || Bool.random(using: &rng) {
                let view = views[Int.random(in: 0..<views.count, using: &rng)]
                if let t = lens.select(view, writes: UInt64(step)) { inFlight.append(t) }
            } else {
                let i = Int.random(in: 0..<inFlight.count, using: &rng)
                lens.land(inFlight.remove(at: i))
            }
            let drawn = Self.drawnCollection(lens.drawn)
            if drewSomething { #expect(drawn != nil) }
            if drawn != nil { drewSomething = true }
        }
    }
}
