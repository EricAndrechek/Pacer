import Foundation
import PacerClient
import PacerCore
import Testing
@testable import PacerFeed

private typealias Values = MenuBarLabelSettings.Values

private func json(_ text: String) throws -> JSON {
    try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
}

private func text(_ value: JSON) throws -> String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    return String(decoding: try encoder.encode(value), as: UTF8.self)
}

@Suite("The menu bar's setting")
struct MenuBarSettingTests {
    @Test("Where nothing was said it draws what it always drew, and nothing of that is written")
    func unsaid() throws {
        #expect(MenuBarSetting.values(nil) == .unsaid)
        #expect(MenuBarSetting.values(try json("{}")) == .unsaid)
        #expect(MenuBarSetting.carried(.unsaid) == nil)
        #expect(try text(MenuBarSetting.value(.unsaid, keeping: nil)) == "{}")
    }

    @Test("Everything that the card can choose comes back as it was")
    func roundTrip() throws {
        let chosen = Values(
            chips: "icon,five_hour_pct,seven_day_pct,scoped_pct:seven_day|Fable|,account_pct:acme|seven_day,today_cost,today_tokens,active_model",
            iconStyle: "ring_fill", iconDriver: "seven_day", ringWindows: "five_hour,seven_day,seven_day|Fable|")
        let value = MenuBarSetting.value(chosen, keeping: nil)
        #expect(try text(value) == #"""
            {"chips":[{"show":"icon"},{"limit":"five_hour","show":"used"},{"limit":"seven_day","show":"used"},{"limit":"seven_day|Fable|","show":"used"},{"account":"acme","limit":"seven_day","show":"used"},{"show":"cost_today"},{"show":"tokens_today"},{"show":"model"}],"icon":"ring","icon_limit":"seven_day","rings":["five_hour","seven_day","seven_day|Fable|"]}
            """#)
        #expect(MenuBarSetting.values(value) == chosen)
        for (style, word) in [("gauge_needle", "gauge"), ("ring_fill", "ring"), ("dot", "dot"), ("activity_rings", "rings")] {
            var look = chosen
            look.iconStyle = style
            #expect(MenuBarSetting.values(MenuBarSetting.value(look, keeping: nil)).iconStyle == style)
            #expect(MenuBarSetting.values(try json(#"{"icon":"\#(word)"}"#)).iconStyle == style)
        }
    }

    @Test("An empty list of chips is no item in the menu bar")
    func noChips() throws {
        var none = Values.unsaid
        none.chips = ""
        let value = MenuBarSetting.value(none, keeping: nil)
        #expect(try text(value) == #"{"chips":[]}"#)
        #expect(MenuBarSetting.values(value).chips == "")
    }

    @Test("What a newer Pacer said stays, and so does what nobody changed here")
    func keeps() throws {
        let old = try json(#"""
            {"chips":[{"show":"weather"},{"show":"icon"},{"limit":"five_hour","show":"used"},{"show":"tides","by":"moon"}],
             "icon":"sparkle","glow":true}
            """#)
        // An icon this app cannot draw is drawn as where nothing was said.
        let shown = MenuBarSetting.values(old)
        #expect(shown.chips == "icon,five_hour_pct")
        #expect(shown.iconStyle == Values.unsaid.iconStyle)

        var changed = shown
        changed.chips = "icon,today_cost"
        let value = MenuBarSetting.value(changed, keeping: old)
        // Each unknown chip after the one it came after, or at the end where that one was taken out.
        #expect(try text(value) == #"""
            {"chips":[{"show":"weather"},{"show":"icon"},{"show":"cost_today"},{"by":"moon","show":"tides"}],"glow":true,"icon":"sparkle"}
            """#)

        // A field nobody changed is not written.
        var ringed = MenuBarSetting.values(try json(#"{"chips":[{"show":"icon"}]}"#))
        ringed.iconDriver = "seven_day"
        #expect(try text(MenuBarSetting.value(ringed, keeping: try json(#"{"chips":[{"show":"icon"}]}"#)))
            == #"{"chips":[{"show":"icon"}],"icon_limit":"seven_day"}"#)
    }

    @Test("What a Mac had is carried as far as it is not what holds without it")
    func carried() throws {
        var had = Values.unsaid
        had.chips = "icon,seven_day_pct"
        had.iconStyle = "gauge_needle"
        let value = try #require(MenuBarSetting.carried(had))
        #expect(try text(value) == #"{"chips":[{"show":"icon"},{"limit":"seven_day","show":"used"}],"icon":"gauge"}"#)
        #expect(MenuBarSetting.values(value) == had)
    }

    @Test("A Mac's carry can leave out the chips of one account each")
    func carriedWithoutAccounts() throws {
        var had = Values.unsaid
        had.chips = "icon,account_pct:acme|seven_day,seven_day_pct"
        let whole = try #require(MenuBarSetting.carried(had))
        #expect(try text(whole).contains(#""account":"acme""#))
        let without = try #require(MenuBarSetting.carried(had, withAccounts: false))
        #expect(try text(without) == #"{"chips":[{"show":"icon"},{"limit":"seven_day","show":"used"}]}"#)
        // Nothing left to say where only account chips differed from what holds.
        var only = Values.unsaid
        only.chips = "account_pct:acme|seven_day"
        #expect(try text(try #require(MenuBarSetting.carried(only, withAccounts: false))) == #"{"chips":[]}"#)
    }
}
