import Foundation
import Testing
@testable import PacerCore

// The fixture is the shape macOS 27 writes for a Swift `fatalError` (verified against a real report on 2026-11-02), trimmed and
// with synthetic paths and ids.

@Suite("Crash report forwarder")
struct CrashReportForwarderTests {

    static let ips = """
    {"app_name":"PacerWidgets","timestamp":"2026-11-02 11:07:31.00 -0500","app_version":"0.8.0","slice_uuid":"33434d12-5757-3524-84da-a4caf748dab7","build_version":"1790000000","bug_type":"309","os_version":"macOS 27.0.1 (26A434)","incident_id":"9FFE509D-0766-40E1-BF08-BF53B3B7F00B"}
    {"codeSigningTeamID":"YZXWMJ5VBY","procName":"PacerWidgets","procPath":"/Users/alice/Applications/Pacer.app/Contents/PlugIns/PacerWidgets.appex/Contents/MacOS/PacerWidgets","captureTime":"2026-11-02 11:07:31.6421 -0500","osVersion":{"train":"macOS 27.0.1","build":"26A434"},"exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP"},"termination":{"indicator":"Trace/BPT trap: 5"},"faultingThread":0,"threads":[{"frames":[{"imageOffset":1445196,"symbol":"_assertionFailure(_:_:file:line:flags:)","imageIndex":1},{"imageOffset":1992,"symbol":"level2(_:)","imageIndex":0},{"imageOffset":204416,"symbol":"start","imageIndex":2}]}],"usedImages":[{"name":"PacerWidgets","uuid":"33434d12-5757-3524-84da-a4caf748dab7","base":4362764288,"size":16384,"arch":"arm64"},{"name":"libswiftCore.dylib","uuid":"c9b36da7-bb34-35af-bc5d-91ecbcaa9ed0","base":7042973696,"size":5869104,"arch":"arm64e"},{"name":"dyld","uuid":"d341ddcb-7969-3a9c-8e03-0cf4751398a9","base":6696476672,"size":784100,"arch":"arm64e"},{"base":0,"size":0,"uuid":"00000000-0000-0000-0000-000000000000"}]}
    """

    private func event(_ text: String = ips) throws -> [String: Any] {
        let report = try #require(CrashReportForwarder.report(
            fromIPS: text, home: "/Users/alice",
            release: { v, b, _ in "com.ericandrechek.pacer@\(v)+\(b)" }, environment: "production"))
        return try #require(try JSONSerialization.jsonObject(with: report.eventJSON) as? [String: Any])
    }

    @Test("frames are absolute addresses, oldest first, with macOS's symbol names")
    func frames() throws {
        let ev = try event()
        let values = try #require((ev["exception"] as? [String: Any])?["values"] as? [[String: Any]])
        let frames = try #require((values[0]["stacktrace"] as? [String: Any])?["frames"] as? [[String: Any]])
        #expect(frames.count == 3)
        #expect(frames.first?["function"] as? String == "start")
        #expect(frames.last?["function"] as? String == "_assertionFailure(_:_:file:line:flags:)")
        // base 7042973696 + 1445196
        #expect(frames.last?["instruction_addr"] as? String == "0x1a3e14d4c")
        #expect(values[0]["type"] as? String == "EXC_BREAKPOINT")
    }

    @Test("debug images carry UUID and load address; the empty placeholder image is dropped")
    func images() throws {
        let ev = try event()
        let images = try #require((ev["debug_meta"] as? [String: Any])?["images"] as? [[String: Any]])
        #expect(images.count == 3)
        #expect(images[0]["debug_id"] as? String == "33434d12-5757-3524-84da-a4caf748dab7")
        #expect(images[0]["image_addr"] as? String == "0x1040a8000")
    }

    @Test("release and process are set; the report's paths never appear")
    func releaseAndPrivacy() throws {
        let ev = try event()
        #expect(ev["release"] as? String == "com.ericandrechek.pacer@0.8.0+1790000000")
        #expect((ev["tags"] as? [String: Any])?["process"] as? String == "PacerWidgets")
        let json = String(decoding: try JSONSerialization.data(withJSONObject: ev), as: UTF8.self)
        #expect(!json.contains("alice"))
    }

    @Test("the event id survives scrubbing: 32 lowercase hex, as Sentry requires")
    func eventId() throws {
        let ev = try event()
        let id = try #require(ev["event_id"] as? String)
        #expect(id.count == 32)
        #expect(id.allSatisfy { $0.isHexDigit && !$0.isUppercase })
    }

    @Test("reports for other processes are ignored")
    func otherProcess() {
        let other = Self.ips.replacingOccurrences(of: "\"procName\":\"PacerWidgets\"", with: "\"procName\":\"Safari\"")
            .replacingOccurrences(of: "\"app_name\":\"PacerWidgets\"", with: "\"app_name\":\"Safari\"")
        #expect(CrashReportForwarder.report(fromIPS: other, release: { _, _, _ in nil }, environment: "x") == nil)
    }

    /// What somebody built for themselves has their team or none, and is not ours to hear of.
    @Test("a program of the same name that Pacer did not sign is nobody's business", arguments: ["", "ACME123456"])
    func anotherTeam(_ team: String) {
        let other = Self.ips.replacingOccurrences(of: "YZXWMJ5VBY", with: team)
        #expect(CrashReportForwarder.report(fromIPS: other, release: { _, _, _ in nil }, environment: "x") == nil)
    }

    // MARK: - The engine

    /// As macOS 27 writes it for a Rust program (2026-12-19), the newest frame first.
    private func engine(_ exception: String, _ signal: String, _ symbols: [String]) -> String {
        let frames = symbols.map { #"{"imageOffset":4096,"symbol":"\#($0)","imageIndex":0}"# }.joined(separator: ",")
        return """
        {"app_name":"pacerd","app_version":"","build_version":"","bug_type":"309","incident_id":"9FFE509D-0766-40E1-BF08-BF53B3B7F00C"}
        {"codeSigningTeamID":"YZXWMJ5VBY","procName":"pacerd","captureTime":"2026-11-02 11:07:31.6421 -0500","exception":{"type":"\(exception)","signal":"\(signal)"},"faultingThread":0,"threads":[{"frames":[\(frames)]}],"usedImages":[{"name":"pacerd","uuid":"33434d12-5757-3524-84da-a4caf748dab7","base":4362764288,"size":16384,"arch":"arm64"}]}
        """
    }

    private static let bottom = [
        "_RNvCs25vjHOaL5T7_5pacer4main",
        "_RINvNtNtCslElat0oqjV8_3std3sys9backtrace28___rust_begin_short_backtraceFEuuECs25vjHOaL5T7_5pacer",
        "main", "start",
    ]

    @Test("a fault of the engine is told, with names that a person can read")
    func engineFault() throws {
        var asked: (version: String, build: String, at: Date?)?
        let text = engine("EXC_BAD_ACCESS", "SIGSEGV", Self.bottom)
        let report = try #require(CrashReportForwarder.report(
            fromIPS: text, release: { asked = ($0, $1, $2); return "com.ericandrechek.pacer@1.0.0+1" }, environment: "x"))
        #expect(report.processName == "pacerd")
        // macOS does not know its version, so whoever asks is told when it was.
        #expect(asked?.version == "" && asked?.build == "")
        #expect(asked?.at == report.captureTime && report.captureTime != nil)
        let event = try #require(try JSONSerialization.jsonObject(with: report.eventJSON) as? [String: Any])
        let values = (event["exception"] as? [String: Any])?["values"] as? [[String: Any]]
        let frames = (values?.first?["stacktrace"] as? [String: Any])?["frames"] as? [[String: Any]]
        #expect(frames?.compactMap { $0["function"] as? String } == [
            "start", "main", "std::sys::backtrace::__rust_begin_short_backtrace::pacer", "pacer::main",
        ])
    }

    @Test("no memory left is told, and a panic that the engine notes itself is not")
    func engineAborts() {
        func isTold(_ top: [String]) -> Bool {
            let text = engine("EXC_CRASH", "SIGABRT", top + Self.bottom)
            return CrashReportForwarder.report(fromIPS: text, release: { _, _, _ in nil }, environment: "x") != nil
        }
        #expect(isTold(["abort", "_RNvNtCslElat0oqjV8_3std5alloc8rust_oom"]))
        #expect(!isTold(["abort", "_RNvNtCslElat0oqjV8_3std9panicking15panic_with_hook"]))
        #expect(!isTold(["abort", "_RNvNtCsaHfKWZq67oM_4core9panicking16panic_in_cleanup"]))
    }

    @Test("Rust's names", arguments: [
        ("_RNvNtNtNtCslElat0oqjV8_3std3sys3pal4unix14abort_internal", "std::sys::pal::unix::abort_internal"),
        ("_RNCNvNtCslElat0oqjV8_3std5alloc8rust_oom0B5_", "std::alloc::rust_oom"),
        ("_RNvCs6dWlJzLIJ2Z_7___rustc17rust_begin_unwind", "__rustc::rust_begin_unwind"),
        ("__pthread_kill", nil), ("_R", nil), ("_RNvC99a", nil),
    ] as [(String, String?)])
    func rustNames(_ symbol: String, _ name: String?) {
        #expect(RustSymbol.readable(symbol) == name)
    }

    @Test("a truncated report is skipped, not crashed on")
    func truncated() {
        #expect(CrashReportForwarder.report(fromIPS: String(Self.ips.prefix(400)),
                                            release: { _, _, _ in nil }, environment: "x") == nil)
    }

    @Test("only Pacer's report files are candidates")
    func candidates() {
        #expect(CrashReportForwarder.isCandidate(fileName: "pacerd-2026-11-02-110731.ips"))
        #expect(CrashReportForwarder.isCandidate(fileName: "PacerWidgets-2026-11-02-110731.ips"))
        // The SDK in the app tells those.
        #expect(!CrashReportForwarder.isCandidate(fileName: "Pacer-2026-11-02-110731.ips"))
        #expect(!CrashReportForwarder.isCandidate(fileName: "pacerd-crashy-2026-11-02-110731.diag"))
        #expect(!CrashReportForwarder.isCandidate(fileName: "SFA-ckks.json_2026-11-02.diag"))
    }
}
