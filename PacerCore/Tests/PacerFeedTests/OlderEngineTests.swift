import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import Testing

@Suite("An engine that is not the app's own")
struct OlderEngineTests {
    private func build(_ version: String, _ build: Int? = nil) -> EngineBuild { EngineBuild(version: version, build: build) }

    @Test func whichOfTwoIsOlder() {
        #expect(build("0.9.23").isOlder(than: build("1.0.0")))
        #expect(build("1.2.0").isOlder(than: build("1.10.0")))
        #expect(!build("1.10.0").isOlder(than: build("1.2.0", 9)))
        // Of one version the one that was built of older sources.
        #expect(build("1.0.0", 4).isOlder(than: build("1.0.0", 5)))
        #expect(!build("1.0.0", 5).isOlder(than: build("1.0.0", 5)))
        // Nobody can tell.
        #expect(!build("1.0.0").isOlder(than: build("1.0.0", 5)))
        #expect(!build("1.0.0", 4).isOlder(than: build("1.0.0")))
    }

    @Test func whatTheProgramSaysOfItself() {
        #expect(EngineBuild(printed: "pacer 1.0.0\nbuild 1766000000\n") == build("1.0.0", 1_766_000_000))
        #expect(EngineBuild(printed: "pacer 1.0.0\n") == build("1.0.0"))
        #expect(EngineBuild(printed: "pacer 1.0.0\nbuild\n") == build("1.0.0"))
        #expect(EngineBuild(printed: "sh: not found") == nil)
        #expect(EngineBuild(printed: "") == nil)
    }

    @Test func onlyAnotherAndOlderOneIsSaid() {
        let other = BackgroundAgent.Engine.another(path: "/opt/acme/bin/pacer")
        let said = OlderEngine(other, answering: build("1.0.0", 4), own: build("1.0.0", 5))
        #expect(said?.text.contains("/opt/acme/bin/pacer") == true)
        #expect(said?.text.contains("pacer update") == true)
        #expect(OlderEngine(other, answering: build("1.0.0", 6), own: build("1.0.0", 5)) == nil)
        #expect(OlderEngine(other, answering: nil, own: build("1.0.0", 5)) == nil)
        // The app's own ends by itself once its file is another one.
        #expect(OlderEngine(.ours, answering: build("1.0.0", 4), own: build("1.0.0", 5)) == nil)
        // A second copy of the app has a switch, and no command that would update it.
        let copy = OlderEngine(.another(path: "/Users/someone/Desktop/Pacer.app/Contents/MacOS/pacerd"),
                               answering: build("0.9"), own: build("1.0.0"))
        #expect(copy?.text.contains("Keep counting in the background") == true)
        #expect(copy?.text.contains("pacer update") == false)
    }
}
