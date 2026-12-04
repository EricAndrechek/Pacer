import Foundation
import SwiftData
import PacerTestSandbox
import Testing
@testable import PacerCore

// The raw archive's hourly check runs on an actor of its own, beside the scan
// (#527), and compares the archive with the store's rollups only across a
// stretch no cycle wrote in. `ScanCoordinator.quietMark(on:)` is how it tells:
// nil while a cycle is under way on that store, and a count that moves with
// every cycle started there, and only there.

private func fixtureRoot() throws -> URL {
    let root = URL(fileURLWithPath: TestSandbox.path)
        .appendingPathComponent("pacer-quiet-mark-\(UUID().uuidString)")
    let project = root.appendingPathComponent("projects/-Users-test-alpha")
    try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
    let fields: [String: Any] = [
        "type": "assistant",
        "timestamp": "2026-04-30T12:00:00.000Z",
        "requestId": "req-1",
        "cwd": "/Users/test/alpha",
        "sessionId": "sess-quiet",
        "message": [
            "model": "claude-opus-4-7",
            "id": "msg-1",
            "stop_reason": "end_turn",
            "usage": [
                "input_tokens": 100,
                "output_tokens": 50,
                "cache_read_input_tokens": 0,
                "cache_creation": ["ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 0],
            ],
        ] as [String: Any],
    ]
    let line = String(data: try JSONSerialization.data(withJSONObject: fields), encoding: .utf8)!
    try (line + "\n").write(to: project.appendingPathComponent("sess-quiet.jsonl"),
                            atomically: true, encoding: .utf8)
    return root
}

/// Holds the cycle at its hook until the test lets it go.
@ScanActor
private final class Hold {
    private var waiter: CheckedContinuation<Void, Never>?
    private var isOpen = false
    private(set) var reached = false

    func wait() async {
        reached = true
        guard !isOpen else { return }
        await withCheckedContinuation { waiter = $0 }
    }

    func open() {
        isOpen = true
        waiter?.resume()
        waiter = nil
    }
}

@Suite("Scan quiet mark")
struct ScanQuietMarkTests {

    @ScanActor
    @Test("nil while a cycle is under way on the store, one more once it ends, and no other store's")
    func markFollowsCyclesOnItsOwnStore() async throws {
        let root = try fixtureRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let scanned = try PacerStore.makeInMemoryContainer()
        let other = try PacerStore.makeInMemoryContainer()
        let coordinator = ScanCoordinator(
            container: scanned,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]))
        let hold = Hold()
        coordinator.beforeRecomputeHook = { await hold.wait() }

        let before = try #require(ScanCoordinator.quietMark(on: scanned))
        let otherBefore = ScanCoordinator.quietMark(on: other)
        #expect(otherBefore != nil)

        let cycle = Task { @ScanActor in try await coordinator.runOnce() }
        let deadline = Date().addingTimeInterval(60)
        while !hold.reached, Date() < deadline { try await Task.sleep(for: .milliseconds(5)) }
        #expect(hold.reached)

        // Part-way: samples inserted, rollups not yet rebuilt.
        #expect(ScanCoordinator.quietMark(on: scanned) == nil)
        #expect(ScanCoordinator.quietMark(on: other) == otherBefore)

        hold.open()
        _ = try await cycle.value
        #expect(ScanCoordinator.quietMark(on: scanned) == before + 1)
        #expect(ScanCoordinator.quietMark(on: other) == otherBefore)
    }
}
