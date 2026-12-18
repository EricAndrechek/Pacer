import Foundation
import PacerTestSandbox
import Security
import Testing
@testable import PacerCore

/// Only a Pacer its own team signed looks for updates (#679), and no fault on a
/// Mac may take a released one out of that group.
@Suite("Who gets updates")
struct UpdateEligibilityTests {
    private typealias Signature = UpdateEligibility.Signature

    @Test func theDecision() {
        #expect(UpdateEligibility.allowsUpdates(.team("YZXWMJ5VBY")))
        #expect(!UpdateEligibility.allowsUpdates(.team("ABCDE12345")))
        #expect(!UpdateEligibility.allowsUpdates(.noTeam))
        // Released builds are the ones that must never stop.
        #expect(UpdateEligibility.allowsUpdates(.unreadable(errSecCSStaticCodeNotFound)))
        #expect(UpdateEligibility.allowsUpdates(.unreadable(nil)))
    }

    /// Security's answers, as it gives them.
    @Test func readingTheAnswer() {
        func read(_ status: OSStatus = errSecSuccess, _ information: [CFString: Any] = [:]) -> Signature {
            UpdateEligibility.signature(status: status, information: information as NSDictionary as? [String: Any] ?? [:])
        }
        let adhoc = SecCodeSignatureFlags.adhoc.rawValue
        #expect(read(errSecSuccess, [
            kSecCodeInfoIdentifier: "com.example.app", kSecCodeInfoFlags: 0x10000,
            kSecCodeInfoTeamIdentifier: "ABCDE12345", kSecCodeInfoCertificates: ["leaf"],
        ]) == .team("ABCDE12345"))
        // Signed ad hoc, by the linker or by hand.
        #expect(read(errSecSuccess, [kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: adhoc]) == .noTeam)
        // Signed with a certificate the builder made.
        #expect(read(errSecSuccess, [
            kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: 0, kSecCodeInfoCertificates: ["leaf"],
        ]) == .noTeam)
        // Not signed: no identifier, or the error.
        #expect(read() == .noTeam)
        #expect(read(errSecCSUnsigned) == .noTeam)
        // Errors, and a success that left the signature out: not "no team".
        #expect(read(errSecCSStaticCodeNotFound) == .unreadable(errSecCSStaticCodeNotFound))
        #expect(read(errSecSuccess, [kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: 0x10000])
            == .unreadable(errSecCSSignatureFailed))
        #expect(read(errSecSuccess, [
            kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: 0x10000, kSecCodeInfoTeamIdentifier: "",
        ]) == .unreadable(errSecCSSignatureFailed))
    }

    /// The real call, on files whose signature is known.
    @Test func readingRealFiles() throws {
        func read(_ path: String) throws -> Signature {
            var code: SecStaticCode?
            let status = SecStaticCodeCreateWithPath(URL(fileURLWithPath: path) as CFURL, [], &code)
            try #require(status == errSecSuccess)
            return UpdateEligibility.signature(of: try #require(code))
        }
        let plain = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("unsigned-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: plain) }
        try Data("#!/bin/sh\n".utf8).write(to: plain)
        #expect(try read(plain.path) == .noTeam)
        // Apple's own tools have certificates and no team.
        #expect(try read("/bin/ls") == .noTeam)
        // Whoever signed the test runner, its signature can be read.
        if case .unreadable(let status) = UpdateEligibility.runningSignature() {
            Issue.record("the running process's signature was not read: \(String(describing: status))")
        }
    }
}
