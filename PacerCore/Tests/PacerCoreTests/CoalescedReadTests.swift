import Foundation
import Testing
@testable import PacerCore

/// The App Group defaults' change observers read off the main thread, one
/// read at a time: a burst of writes (the telemetry send budget's, all night)
/// is two reads, and the last change is never missed.
@MainActor
@Suite("Coalesced defaults read")
struct CoalescedReadTests {
    final class Box: @unchecked Sendable {
        let lock = NSLock()
        private var _value = 0
        var value: Int {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
    }

    @Test func aBurstOfRequestsIsTwoReadsAndTheLastValueLands() async {
        let source = Box()
        var applied: [Int] = []
        let read = CoalescedRead(read: { source.value }, apply: { applied.append($0) })
        source.value = 1
        read.request()
        for v in 2...6 {
            source.value = v
            read.request()
        }
        for _ in 0..<200 {
            if read.reads == 2 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        for _ in 0..<20 { await Task.yield() }
        #expect(read.reads == 2)
        #expect(applied.last == 6)
    }

    @Test func theReadIsOffTheMainThread() async {
        let onMain = Box()
        let read = CoalescedRead(read: { onMain.value = Thread.isMainThread ? 1 : 2; return 0 },
                                 apply: { _ in })
        read.request()
        for _ in 0..<200 {
            if read.reads == 1 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(onMain.value == 2)
    }

    final class Source: @unchecked Sendable {
        let lock = NSLock()
        private var _value = 1
        private var _blockFirst = true
        let proceed = DispatchSemaphore(value: 0)
        private var _started = false
        var started: Bool { lock.withLock { _started } }
        var value: Int {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        /// The first read takes its value, then waits: a write lands mid-read.
        func read() -> Int {
            let v = value
            let block = lock.withLock { () -> Bool in defer { _blockFirst = false }; return _blockFirst }
            if block {
                lock.withLock { _started = true }
                proceed.wait()
            }
            return v
        }
    }

    @Test func aWriteLandingMidReadIsReadAgain() async {
        let source = Source()
        var applied: [Int] = []
        let read = CoalescedRead(read: { source.read() }, apply: { applied.append($0) })
        read.request()
        // Wait for the first read to have taken its value.
        for _ in 0..<400 where !source.started {
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(source.started)
        source.value = 2
        read.request()
        source.proceed.signal()
        for _ in 0..<400 {
            if read.reads == 2 { break }
            try? await Task.sleep(for: .milliseconds(5))
        }
        #expect(applied == [1, 2])
    }
}
