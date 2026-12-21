import Testing
@testable import PacerCore

struct ProcessUsageTests {
    @Test func theLineRoundsToMegabytesOfAMillionBytes() {
        #expect(ProcessUsage.memoryLine(footprint: 412_400_000, peak: 2_190_600_000)
                == "footprint 412 MB peak 2191 MB")
        #expect(ProcessUsage.memoryLine(footprint: 0, peak: 499_999) == "footprint 0 MB peak 0 MB")
    }

    @Test func thisProcessHoldsMemoryAndItsPeakIsNotBelowIt() {
        let usage = ProcessUsage.now()
        #expect(usage.footprint > 0)
        #expect(usage.peakFootprint >= usage.footprint)
    }
}
