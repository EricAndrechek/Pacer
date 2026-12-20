import Foundation
import PacerClient
import PacerCore
import SwiftUI

/// Where other programs can ask: the setting `api.port`, and what became of it.
public struct PortSettings: Equatable, Sendable {
    public let setting: Setting
    /// Nil where it is off.
    public let now: About.Port?
    public let hasToken: Bool

    public init(_ daemon: PacerClient) async throws {
        async let setting = daemon.setting(.apiPort)
        async let about = daemon.about()
        async let token = daemon.apiToken()
        (self.setting, now, hasToken) = try await (setting, about.port, token.isSet)
    }
}

/// The fields of it, as somebody types them.
public struct PortDraft: Equatable, Sendable {
    public var port: String
    public var address: String
    private var value: [String: JSON]

    public init(_ value: JSON?) {
        self.value = value?.object ?? [:]
        port = String(Int(value?["port"]?.number ?? 7223))
        address = value?["address"]?.text ?? "127.0.0.1"
    }

    public var isOn: Bool { value["on"]?.bool ?? false }
    public var number: Int? { Int(port.trimmingCharacters(in: .whitespaces)).flatMap { (1...65535).contains($0) ? $0 : nil } }

    /// Whether only programs on this computer reach it.
    public var isHereAlone: Bool {
        let address = address.trimmingCharacters(in: .whitespaces).lowercased()
        return ["", "localhost", "::1"].contains(address) || address.hasPrefix("127.")
    }

    /// Nil where the port is no number of one.
    public func json(on: Bool) -> JSON? {
        guard let number else { return nil }
        let address = address.trimmingCharacters(in: .whitespaces)
        var value = value
        value["on"] = .bool(on)
        value["port"] = .number(Double(number))
        value["address"] = .text(address.isEmpty ? "127.0.0.1" : address)
        return .object(value)
    }

    public func isLike(_ said: JSON?) -> Bool {
        let other = PortDraft(said)
        return port == other.port && address == other.address
    }
}

/// How it stands with it, in a line below the switch.
public struct PortLine: Equatable, Sendable {
    public let color: Color
    public let text: String
    public var isTrouble = false

    public init(_ now: PortSettings?, isOn: Bool) {
        if let trouble = now?.now?.trouble, isOn {
            (color, text, isTrouble) = (.red, trouble, true)
        } else if let at = now?.now?.at, isOn {
            (color, text) = (.green, "Answering at \(at)")
        } else {
            (color, text) = (.secondary, isOn ? "Starting…" : "Off")
        }
    }
}
