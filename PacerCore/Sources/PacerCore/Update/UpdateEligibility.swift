import Foundation
import Security

/// Which builds of Pacer look for updates: the ones Pacer's own team signed
/// (#679).
///
/// **Why.** A Pacer built from source under another Apple team carries the same
/// `SUFeedURL` as a release, so it checked the official feed and offered the
/// official build in place of the builder's own. macOS takes a Pacer signed by
/// another team for another app: its permissions are asked for again, and its
/// App Group, named after the team, is another container, so the history
/// appears to vanish.
///
/// **A released Pacer must never be caught by this:** one that stops checking
/// is stranded for good. So updates are off only for a signature that was read
/// and names another team or none. Anything less checks for updates as every
/// Pacer did before this rule; at worst a source build does too. That includes
/// an answer of "not signed": a bundle whose executable is missing or cut short
/// (a disk fault, an update half written) reads exactly like one.
public enum UpdateEligibility {
    /// The team that signs releases, and the owner's own `make install`.
    /// Moving releases to another team means changing it here in the release
    /// that moves (docs/releasing.md, "Who gets updates"); `SparkleConfigTests`
    /// keeps it equal to the one `bin/ship.sh` checks.
    public static let releaseTeam = "YZXWMJ5VBY"

    /// Who signed a build, as far as its signature says.
    public enum Signature: Equatable, Sendable {
        case team(String)
        /// Read, and it names no team: signed ad hoc, or with a certificate
        /// that is not Apple's.
        case noTeam
        /// Not read, or there is none to read: the status Security gave, or nil
        /// when it gave no answer in time.
        case unreadable(OSStatus?)
    }

    public static func allowsUpdates(_ signature: Signature) -> Bool {
        switch signature {
        case .team(let team): return team == releaseTeam
        case .noTeam: return false
        case .unreadable: return true
        }
    }

    /// The running app's signature. Asks for nothing and checks nothing on the
    /// network, but it can wait for a system service: call it off the main
    /// thread.
    public static func runningSignature() -> Signature {
        var code: SecCode?
        let status = SecCodeCopySelf([], &code)
        guard status == errSecSuccess, let code else { return .unreadable(status) }
        var onDisk: SecStaticCode?
        let found = SecCodeCopyStaticCode(code, [], &onDisk)
        guard found == errSecSuccess, let onDisk else { return .unreadable(found) }
        return signature(of: onDisk)
    }

    static func signature(of code: SecStaticCode) -> Signature {
        var information: CFDictionary?
        // Without this flag the team is left out.
        let flags = SecCSFlags(rawValue: kSecCSSigningInformation)
        let status = SecCodeCopySigningInformation(code, flags, &information)
        return signature(status: status, information: information as? [String: Any] ?? [:])
    }

    /// What `SecCodeCopySigningInformation` answered. It reports success even
    /// when part of the signature could not be read, or none of it, so "no team"
    /// is only believed when something else in the answer explains it.
    static func signature(status: OSStatus, information: [String: Any]) -> Signature {
        guard status == errSecSuccess else { return .unreadable(status) }
        if let team = information[kSecCodeInfoTeamIdentifier as String] as? String, !team.isEmpty {
            return .team(team)
        }
        // Every signature has an identifier. Without one Security found none,
        // which is also all it says of an executable that is gone.
        guard let identifier = information[kSecCodeInfoIdentifier as String] as? String, !identifier.isEmpty else {
            return .unreadable(errSecCSUnsigned)
        }
        let flags = (information[kSecCodeInfoFlags as String] as? NSNumber)?.uint32Value ?? 0
        if SecCodeSignatureFlags(rawValue: flags).contains(.adhoc) { return .noTeam }
        // A certificate was read and it has no team: the builder's own.
        if let certificates = information[kSecCodeInfoCertificates as String] as? [Any], !certificates.isEmpty {
            return .noTeam
        }
        return .unreadable(errSecCSSignatureFailed)
    }
}
