import Foundation

/// What a test changes for the whole process, one test at a time, whatever suite it is in.
///
/// Suites run side by side, and `.serialized` only orders the tests of one suite. `Log.sink` is
/// one sink for the process: a test that put its own in while another suite's test had one there
/// would take that test's lines, and put back the wrong one after. Every test that swaps it takes
/// the turn `"Log.sink"`.
public enum TestTurn {
    public static func take<T>(_ name: String, isolation: isolated (any Actor)? = #isolation,
                               _ body: () async throws -> T) async rethrows -> T {
        await Turns.shared.begin(name)
        do {
            let value = try await body()
            await Turns.shared.end(name)
            return value
        } catch {
            await Turns.shared.end(name)
            throw error
        }
    }
}

private actor Turns {
    static let shared = Turns()

    private var taken: Set<String> = []
    private var waiting: [String: [CheckedContinuation<Void, Never>]] = [:]

    func begin(_ name: String) async {
        guard taken.contains(name) else {
            taken.insert(name)
            return
        }
        await withCheckedContinuation { waiting[name, default: []].append($0) }
    }

    /// The next who waits has it then, or nobody.
    func end(_ name: String) {
        guard var queue = waiting[name], !queue.isEmpty else {
            taken.remove(name)
            return
        }
        let next = queue.removeFirst()
        waiting[name] = queue
        next.resume()
    }
}
