import PacerClient
import SwiftUI

/// How it stands with the plugin for agents, as the card in Settings says it.
public struct SkillLine: Equatable, Sendable {
    public let color: Color
    public let text: String
    /// 0.9's, which is no plugin and goes on working.
    public let hasOldCopy: Bool

    public init(_ now: SetupAnswer, hasOldCopy: Bool) {
        self.hasOldCopy = hasOldCopy
        if let trouble = now.agents.trouble, now.agents.on {
            (color, text) = (.orange, trouble)
        } else if now.agents.on {
            (color, text) = (.green, "On. Agents wait at a limit.")
        } else if hasOldCopy {
            (color, text) = (.secondary, "Off. Agents use the copy from Pacer 0.9.")
        } else {
            (color, text) = (.secondary, "Off. Agents do not wait at a limit.")
        }
    }
}
