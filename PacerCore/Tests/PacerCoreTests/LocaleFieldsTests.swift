import Foundation
import Testing
@testable import PacerCore

@Suite struct LocaleFieldsTests {
    @Test func languageIsThePartBeforeTheFirstSeparator() {
        #expect(LocaleFields.language("en-US") == "en")
        #expect(LocaleFields.language("zh-Hans-CN") == "zh")
        #expect(LocaleFields.language("de_DE") == "de")
        #expect(LocaleFields.language("DE") == "de")
    }

    @Test func bogusCodesBecomeOther() {
        #expect(LocaleFields.language("xx-US") == "other")
        #expect(LocaleFields.language("my secret@example.com") == "other")
        #expect(LocaleFields.language(nil) == "other")
        #expect(LocaleFields.language("") == "other")
        #expect(LocaleFields.region("ZZZ") == "other")
        #expect(LocaleFields.region("/Users/x") == "other")
        #expect(LocaleFields.region("DE") == "DE")
        #expect(LocaleFields.region("de") == "DE")
        #expect(LocaleFields.currency("XXXX") == "other")
        #expect(LocaleFields.currency(nil) == "other")
        #expect(LocaleFields.currency("eur") == "EUR")
    }

    @Test func measurementAndHourCycle() {
        #expect(LocaleFields.measurement(.metric) == "metric")
        #expect(LocaleFields.measurement(.us) == "us")
        #expect(LocaleFields.measurement(.uk) == "uk")
        #expect(LocaleFields.hourCycle(.oneToTwelve) == "12")
        #expect(LocaleFields.hourCycle(.zeroToTwentyThree) == "24")
        #expect(LocaleFields.hourCycle(nil) == "24")
    }

    @Test func payloadHoldsOnlyTheSixEnumerableFields() {
        let a = LocaleFields.attributes(
            preferredLanguages: ["pt-BR", "en-US"], locale: Locale(identifier: "pt_BR@calendar=buddhist"),
            appLocalization: "en")
        #expect(Set(a.keys) == ["env.language", "env.region", "env.currency", "env.measurement",
                                "env.hour_cycle", "env.app_language"])
        #expect(a["env.language"] == "pt")
        #expect(a["env.region"] == "BR")
        #expect(a["env.currency"] == "BRL")
        #expect(a["env.measurement"] == "metric")
        #expect(a["env.hour_cycle"] == "24")
        #expect(a["env.app_language"] == "en")
        // Every value is a short code from a closed set: no identifiers, no keywords.
        for v in a.values { #expect(v.count <= 6 && !v.contains("@") && !v.contains("-") && !v.contains("_")) }
        let junk = LocaleFields.attributes(preferredLanguages: [], locale: Locale(identifier: "x"),
                                           appLocalization: "Base")
        #expect(junk["env.language"] == "other" && junk["env.app_language"] == "other")
    }

    @Test func usageDataOffMeansNothingIsAllowedToLeave() {
        let bag = TestDefaultsBag()
        let s = bag.make(prefix: "locale-consent")
        s.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
        #expect(TelemetryConsent.state(store: s).usage == false)
    }
}
