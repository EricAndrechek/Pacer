import PacerClient

/// What Settings says of what Pacer kept itself before 1.0, while it is still there.
public struct OldHistoryLine: Equatable, Sendable {
    public enum Offer: Sendable { case free, tryAgain }

    public let bytes: Int64
    public let text: String
    public var needsYou = false
    public let offer: Offer?

    /// `trouble` is why it is not taken in, where the program could not even begin.
    public init(_ store: Store, bytes: Int64, trouble: String?) {
        self.bytes = bytes
        if let doing = store.imported?.doing {
            (text, offer) = ("Being added to the new database: \(doing)", nil)
        } else if store.imported?.isWhole == true {
            (text, offer) = ("All of it is in the new database.", .free)
        } else if let trouble = trouble ?? store.imported?.trouble {
            (text, needsYou, offer) = (trouble, true, .tryAgain)
        } else {
            (text, offer) = ("Not in the new database yet.", store.isRead ? .tryAgain : nil)
        }
    }
}
