import Foundation
import SwiftUI

/// A sentence the engine said, ready to draw: its `code` spans as inline Markdown, parsed once when
/// the sentence arrives and not in a view's `body`.
public struct EngineSentence: Equatable, Sendable {
    /// What the engine said, as it said it.
    public let raw: String
    /// With the code spans marked. If the Markdown does not parse, the words with the backticks
    /// taken out, so that none is drawn literally.
    public let styled: AttributedString

    public init(_ raw: String) {
        self.raw = raw
        // Whitespace kept as said: the sentences carry none that is not meant.
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        var styled = (try? AttributedString(markdown: raw, options: options))
            ?? AttributedString(raw.replacingOccurrences(of: "`", with: ""))
        Self.tightenCodeSpaces(&styled)
        self.styled = styled
    }

    /// A space in a monospaced run is as wide as a letter, which reads as two spaces in
    /// "`claude setup-token`". Pulled in to about a proportional space; the characters stay as said.
    private static func tightenCodeSpaces(_ text: inout AttributedString) {
        for run in text.runs where run.inlinePresentationIntent?.contains(.code) == true {
            var at = run.range.lowerBound
            while at < run.range.upperBound {
                let next = text.characters.index(after: at)
                if text.characters[at] == " " { text[at..<next].kern = -3 }
                at = next
            }
        }
    }

    /// The words alone, as a screen reader says them and a test compares them.
    public var plain: String { String(styled.characters) }
}
