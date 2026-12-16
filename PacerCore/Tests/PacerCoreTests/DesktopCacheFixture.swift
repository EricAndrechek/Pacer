import Foundation
import CommonCrypto
@testable import PacerCore

/// Claude Desktop's encrypted token cache as tests build it: the scheme
/// `DesktopOAuth.decrypt` reads (PBKDF2 + AES-128-CBC + `v10` prefix +
/// PKCS#7), in the encrypt direction, so a round trip proves the wiring.
enum DesktopCacheFixture {

    /// Any bytes work as the safeStorage "password"; the production value is
    /// an ASCII base64 string used as-is.
    static let key = Data("pacer-test-safe-storage-key".utf8)

    static func encryptV10(_ plaintext: Data, keyPassword: Data = key) -> String {
        let derived = DesktopOAuth.pbkdf2SHA1(
            password: keyPassword, salt: Data("saltysalt".utf8),
            rounds: 1003, keyLength: kCCKeySizeAES128
        )!
        let iv = Data(repeating: 0x20, count: kCCBlockSizeAES128)
        var out = Data(count: plaintext.count + kCCBlockSizeAES128)
        var moved = 0
        let status = out.withUnsafeMutableBytes { o in
            plaintext.withUnsafeBytes { p in
                derived.withUnsafeBytes { k in
                    iv.withUnsafeBytes { v in
                        CCCrypt(
                            CCOperation(kCCEncrypt),
                            CCAlgorithm(kCCAlgorithmAES),
                            CCOptions(kCCOptionPKCS7Padding),
                            k.baseAddress, derived.count,
                            v.baseAddress,
                            p.baseAddress, plaintext.count,
                            o.baseAddress, o.count,
                            &moved
                        )
                    }
                }
            }
        }
        precondition(status == kCCSuccess)
        out.removeSubrange(moved..<out.count)
        return (Data("v10".utf8) + out).base64EncodedString()
    }

    /// One cache blob: each cache key with its token, all `user:profile`
    /// keys as Desktop writes them, expiring at `expiresAt`.
    static func blob(_ tokens: [String: String], expiresAt: Date, keyPassword: Data = key) -> String {
        var dict: [String: Any] = [:]
        for (cacheKey, token) in tokens {
            dict[cacheKey] = [
                "token": token, "refreshToken": "r-\(token)",
                "expiresAt": Int64(expiresAt.timeIntervalSince1970 * 1000), "subscriptionType": "max",
            ]
        }
        return encryptV10(try! JSONSerialization.data(withJSONObject: dict), keyPassword: keyPassword)
    }
}
