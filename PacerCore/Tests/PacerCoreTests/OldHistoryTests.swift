import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

@Suite struct OldHistoryTests {
    private let folder = URL(filePath: TestSandbox.path).appending(path: "group \(UUID().uuidString)")

    private func write(_ names: String...) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for name in names { try Data(count: 10_000).write(to: folder.appending(path: name)) }
    }

    @Test func theStoreGoesAndNothingElseDoes() throws {
        let others = ["raw-archive.duckdb", "instance.lock", "cli-runs.log", "widgets.json", "pacer.sqlite.bak"]
        for name in others { try write(name) }
        try write("pacer.sqlite", "pacer.sqlite-wal", "pacer.sqlite-shm", "dedup-index.bin")
        let old = OldHistory(folder: folder)
        #expect(old.isThere)
        #expect(try #require(old.bytes()) >= 40_000)
        try old.delete()
        #expect(!old.isThere)
        #expect(old.bytes() == nil)
        #expect(Set(try FileManager.default.contentsOfDirectory(atPath: folder.path)) == Set(others))
    }

    @Test func whereThereNeverWasOneThereIsNothingToFree() throws {
        try write("widgets.json")
        #expect(!OldHistory(folder: folder).isThere)
        #expect(OldHistory(folder: folder).bytes() == nil)
    }
}
