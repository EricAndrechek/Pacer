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
        // Not signed, or nothing left to read it from: Security says the same.
        #expect(read() == .unreadable(errSecCSUnsigned))
        #expect(read(errSecSuccess, [kSecCodeInfoFlags: adhoc]) == .unreadable(errSecCSUnsigned))
        #expect(read(errSecCSUnsigned) == .unreadable(errSecCSUnsigned))
        // Errors, and a success that left the signature out: not "no team".
        #expect(read(errSecCSStaticCodeNotFound) == .unreadable(errSecCSStaticCodeNotFound))
        #expect(read(errSecSuccess, [kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: 0x10000])
            == .unreadable(errSecCSSignatureFailed))
        #expect(read(errSecSuccess, [
            kSecCodeInfoIdentifier: "app", kSecCodeInfoFlags: 0x10000, kSecCodeInfoTeamIdentifier: "",
        ]) == .unreadable(errSecCSSignatureFailed))
    }

    private static func read(_ path: String) throws -> Signature {
        var code: SecStaticCode?
        let status = SecStaticCodeCreateWithPath(URL(fileURLWithPath: path) as CFURL, [], &code)
        // No file to open is an answer too.
        guard status == errSecSuccess else { return .unreadable(status) }
        return UpdateEligibility.signature(of: try #require(code))
    }

    /// The real call, on files whose signature is known.
    @Test func readingRealFiles() throws {
        let plain = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("unsigned-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: plain) }
        try Data("#!/bin/sh\n".utf8).write(to: plain)
        #expect(UpdateEligibility.allowsUpdates(try Self.read(plain.path)))
        // Apple's own tools have certificates and no team.
        #expect(try Self.read("/bin/ls") == .noTeam)
        // Whoever signed the test runner, its signature can be read.
        if case .unreadable(let status) = UpdateEligibility.runningSignature() {
            Issue.record("the running process's signature was not read: \(String(describing: status))")
        }
    }

    /// A released app whose executable is damaged on disk must go on looking
    /// for the update that repairs it.
    @Test(arguments: ["intact", "missing", "empty", "cut short"])
    func aDamagedExecutableLeavesUpdatesOn(_ damage: String) throws {
        let app = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("\(UUID().uuidString).app")
        defer { try? FileManager.default.removeItem(at: app) }
        let folder = app.appendingPathComponent("Contents/MacOS")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let info = ["CFBundleExecutable": "example", "CFBundleIdentifier": "com.example.app", "CFBundlePackageType": "APPL"]
        try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            .write(to: app.appendingPathComponent("Contents/Info.plist"))
        // A signed executable; its signature is at its end.
        let signed = try Data(contentsOf: URL(fileURLWithPath: "/bin/ls"))
        let executable = folder.appendingPathComponent("example")
        switch damage {
        case "missing": break
        case "empty": try Data().write(to: executable)
        case "cut short": try signed.prefix(signed.count / 2).write(to: executable)
        default: try signed.write(to: executable)
        }
        let signature = try Self.read(app.path)
        if damage == "intact" {
            // Read, and no team: the one case here that may turn updates off.
            #expect(signature == .noTeam)
        } else {
            #expect(UpdateEligibility.allowsUpdates(signature), "\(signature)")
        }
    }
}
