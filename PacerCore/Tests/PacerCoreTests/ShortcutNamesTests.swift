import Foundation
import PacerCore
import Testing

/// The actions in Shortcuts, as the shortcuts that people made know them: by the name of the
/// struct, and by the kind of value that they go on with. One that is not here as it was breaks
/// those, so this list only gets longer.
@Suite struct ShortcutNamesTests {
    private let released = [
        "GetUsageIntent": "Double", "GetSevenDayUsageIntent": "Double",
        "GetTodayCostIntent": "Double", "GetWeekCostIntent": "Double", "GetMonthCostIntent": "Double",
        "GetTodayTokensIntent": "Int", "GetFiveHourResetIntent": "Date",
        "GetPacerSnapshotIntent": "String", "RefreshScanIntent": "",
        // Pacer 0.9's, back: shortcuts made with it know them by these names.
        "GetProjectedTodayCostIntent": "Double", "GetWillHitLimitIntent": "Bool", "GetPaceStatusIntent": "String",
    ]

    @Test func everyActionIsThereWithTheValueItGave() throws {
        let file = URL(filePath: #filePath).appending(path: "../../../../App/AppIntents/PacerAppIntents.swift")
        let source = try String(contentsOf: file.standardizedFileURL, encoding: .utf8)
        var found: [String: String] = [:]
        for part in source.components(separatedBy: "\nstruct ").dropFirst() {
            guard let end = part.range(of: ": AppIntent {") else { continue }
            let value = part.components(separatedBy: "ReturnsValue<").dropFirst().first?.prefix { $0 != ">" }
            found[String(part[..<end.lowerBound])] = value.map(String.init) ?? ""
        }
        #expect(found == released)
        #expect(AnalyticsVocabulary.intents == Set(released.keys))
    }
}
