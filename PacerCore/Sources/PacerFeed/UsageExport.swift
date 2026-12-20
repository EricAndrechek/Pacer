import Foundation
import PacerClient
import PacerCore

/// What was used, as a file for a spreadsheet. The columns are those that Pacer has always
/// written, as people have sheets that read them.
public enum UsageExport: CaseIterable, Sendable {
    /// A row for each day.
    case dailyTotals
    /// A row for each model of each day.
    case dailyByModel
    /// A row for each project, of all time.
    case projectTotals

    public var fileName: String {
        switch self {
        case .dailyTotals: "pacer-daily-totals.csv"
        case .dailyByModel: "pacer-daily-by-model.csv"
        case .projectTotals: "pacer-project-totals.csv"
        }
    }

    var columns: [String] {
        let tokens = ["input_tokens", "output_tokens", "cache_read_tokens"]
        let written = ["cache_creation_5m_tokens", "cache_creation_1h_tokens"]
        return switch self {
        case .dailyTotals: ["date"] + tokens + written + ["total_cost_usd"]
        case .dailyByModel: ["date", "model"] + tokens + written + ["total_cost_usd"]
        case .projectTotals: ["project_path"] + tokens + ["sessions", "last_seen", "total_cost_usd"]
        }
    }

    /// Writes all that the daemon knows of `account`, or of all of them. What was at `file` is
    /// replaced when the last row is written, and stays as it was when something goes wrong.
    public func save(to file: URL, of account: String?, from daemon: PacerClient) async throws {
        let files = FileManager.default
        let folder = try files.url(for: .itemReplacementDirectory, in: .userDomainMask, appropriateFor: file, create: true)
        defer { try? files.removeItem(at: folder) }
        let unfinished = folder.appending(path: fileName)
        try Data(CSVField.row(columns).utf8).write(to: unfinished)
        let pen = try FileHandle(forWritingTo: unfinished)
        defer { try? pen.close() }
        try pen.seekToEnd()
        try await rows(of: account, from: daemon) { rows in
            try pen.write(contentsOf: Data(rows.map(CSVField.row).joined().utf8))
        }
        _ = try files.replaceItemAt(file, withItemAt: unfinished)
    }

    private func rows(of account: String?, from daemon: PacerClient,
                      _ write: ([[String]]) throws -> Void) async throws {
        let only: [UsageQuestion.Part: [String]] = account.map { [.account: [$0]] } ?? [:]
        guard self != .projectTotals else {
            return try write(Self.projects(try await daemon.usage(UsageQuestion(by: [.project], only: only))))
        }
        // A year at a time, each written before the next is asked for.
        guard let first = try await daemon.usage(UsageQuestion(only: only)).rows.first?.firstAt else { return }
        let calendar = Calendar.pacerGregorian
        let years = calendar.component(.year, from: first)...max(
            calendar.component(.year, from: first), calendar.component(.year, from: PacerClock.now))
        for year in years {
            let answer = try await daemon.usage(UsageQuestion(
                from: .day("\(year)-01-01"), to: year == years.upperBound ? nil : .day("\(year)-12-31"),
                grain: .day, by: self == .dailyByModel ? [.model] : [], only: only))
            try write(answer.rows.map { row in
                var fields = [row.date ?? ""]
                if self == .dailyByModel { fields.append(CSVField.escape(row.model ?? Usage.unknown)) }
                fields += row.csvTokens
                fields += [String(row.cacheCreation5m), String(row.cacheCreation1h), row.csvCost]
                return fields
            })
        }
    }

    private static func projects(_ used: Usage) -> [[String]] {
        let known = Dictionary((used.projects ?? []).map { ($0.id, $0) }) { first, _ in first }
        let rows = used.rows.map { row in
            let project = row.project.flatMap { known[$0] }
            // One of another computer has no folder here.
            return (place: project?.path ?? project?.repository ?? project?.name ?? Usage.unknown, used: row)
        }
        return rows.sorted { $0.place < $1.place }.map { place, row in
            var fields = [CSVField.escape(place)]
            fields += row.csvTokens
            fields += [String(row.sessions), row.lastAt?.formatted(.iso8601) ?? "", row.csvCost]
            return fields
        }
    }
}

private extension Usage.Row {
    var csvTokens: [String] {
        // Input that may have come from a cache counts as input, as on every screen.
        [String(input + (inputMixed ?? 0)), String(output), String(cacheRead)]
    }

    /// Empty where nobody knows the price, which is not 0.
    var csvCost: String { costUSD.map(CSVField.formatUSD) ?? "" }
}
