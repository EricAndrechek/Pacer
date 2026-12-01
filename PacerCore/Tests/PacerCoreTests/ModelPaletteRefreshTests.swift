import Foundation
import Testing
@testable import PacerUI

/// The palette refresh says when it changed a colour, so the views that baked
/// `pacerModelColor` into rows they keep can rebuild them (#428). On a store
/// of the test's own: refreshing the shared one would recolour every other
/// test's models mid-run.
@Suite("Model palette refresh")
struct ModelPaletteRefreshTests {

    @Test func onlyAModelTheCatalogLacksChangesTheColours() {
        let store = PacerModelPaletteStore()
        // Catalogued models place exactly where the bundled palette has them.
        #expect(!store.refresh(observed: []))
        #expect(!store.refresh(observed: ["claude-opus-4-7", "claude-sonnet-4-6"]))
        #expect(store.current == PacerModelPalette())

        // A version past the catalog reflows its family: a change, once.
        #expect(store.refresh(observed: ["claude-opus-9-1"]))
        #expect(store.current != PacerModelPalette())
        #expect(!store.refresh(observed: ["claude-opus-9-1"]))
    }

    @MainActor
    @Test func theSignalMovesOnEachChange() {
        let signal = PacerModelPaletteSignal()
        #expect(signal.generation == 0)
        signal.noteChange()
        signal.noteChange()
        #expect(signal.generation == 2)
    }
}
