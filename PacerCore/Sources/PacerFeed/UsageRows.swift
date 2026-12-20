import PacerClient
import PacerCore
import PacerUI

// What `/v1/usage` answers, as the tables, the donut lists and the charts take it. Every screen
// makes its rows here, so that a model or a project reads the same on all of them.

public typealias ModelUsageRow = PacerUsageRow<PacerUsageNoExtra>
public typealias PathUsageRow = PacerUsageRow<PacerPathExtra>

public extension Usage.Row {
    /// What has no price yet and is in its tokens, but not in its cost.
    var pendingModels: [String] { unpriced > 0 ? [model ?? PacerPricePending.unnamed] : [] }

    /// Its tokens, and what each kind of them cost.
    var breakdown: CostBreakdown {
        CostBreakdown(
            cost: cost.map {
                CostComponents(input: $0.input, output: $0.output, cacheRead: $0.cacheRead,
                               cacheWrite5m: $0.cacheCreation5m, cacheWrite1h: $0.cacheCreation1h)
            } ?? .zero,
            tokens: TokenBreakdown(
                // Nobody knows what of `inputMixed` a cache served, and there is no sixth kind
                // on any screen. Left out, the tokens of that agent would be missing.
                inputTokens: Int64(input + (inputMixed ?? 0)), outputTokens: Int64(output),
                cacheReadTokens: Int64(cacheRead), cacheCreation5mTokens: Int64(cacheCreation5m),
                cacheCreation1hTokens: Int64(cacheCreation1h)))
    }
}

public extension Sequence<Usage.Row> {
    var pendingModels: [String] { Set(flatMap(\.pendingModels)).sorted() }
}

public extension Usage {
    /// What people read where the daemon has no name for what something was used in or by.
    static let unknown = "(unknown)"

    /// One for each model, of an answer `by: [.model]`. Of all its stretches of time together.
    var modelRows: [ModelUsageRow] {
        let ofModel = Dictionary(grouping: rows) { $0.model ?? Self.unknown }
        var left = Set(ofModel.keys)
        // As the daemon has them.
        let models = rows.map { $0.model ?? Self.unknown }.filter { left.remove($0) != nil }
        return models.map { model in
            let rows = ofModel[model] ?? []
            let used = rows.reduce(CostBreakdown.zero) { $0 + $1.breakdown }
            return PacerUsageRow(
                id: model, label: pacerModelDisplayName(model), color: pacerModelColor(model),
                tokens: used.tokens, costParts: used.cost, cost: rows.reduce(0) { $0 + ($1.costUSD ?? 0) },
                pricePendingModels: rows.pendingModels)
        }
    }

    /// One for each project, of an answer `by: [.project]` without stretches of time. The id is the
    /// daemon's, and `unknown` where nobody knows the project.
    var projectRows: [PathUsageRow] {
        let known = projectsById
        return rows.map { row in
            let project = row.project.flatMap { known[$0] }
            return row.asPath(id: row.project ?? Self.unknown, label: project?.name ?? Self.unknown,
                              place: project?.path ?? project?.repository, folder: project?.path)
        }
    }

    /// One for each place in a project, of an answer `by: [.subfolder]`.
    var subfolderRows: [PathUsageRow] {
        let known = Dictionary((subfolders ?? []).map { ($0.id, $0) }) { first, _ in first }
        return rows.map { row in
            let id = row.subfolder ?? ""
            let trees = known[id]?.worktrees ?? 0
            let used = row.breakdown
            return PacerUsageRow(
                id: id, label: row.subfolder.map { $0.isEmpty ? "(root)" : $0 } ?? Self.unknown,
                subtitle: trees == 0 ? nil : "+\(trees) worktree\(trees == 1 ? "" : "s")",
                tokens: used.tokens, costParts: used.cost, cost: row.costUSD ?? 0,
                pricePendingModels: row.pendingModels,
                extra: PacerPathExtra(sessions: row.sessions, path: known[id]?.path))
        }
    }

    /// One for each session, of an answer `by: [.session]` without stretches of time. Its numbers
    /// and moments are of the time that was asked about, and not of all it ever did.
    var sessionRows: [PacerSessionsTable.Row] {
        let known = Dictionary((sessions ?? []).map { ($0.id, $0) }) { first, _ in first }
        let projects = projectsById
        return rows.compactMap { row in
            guard let id = row.session, let firstAt = row.firstAt, let lastAt = row.lastAt else { return nil }
            let session = known[id]
            let project = session?.project.flatMap { projects[$0] }
            let used = row.breakdown
            return PacerSessionsTable.row(
                id: id, name: session?.name, model: session?.model ?? Self.unknown,
                projectPath: project?.path ?? project?.repository ?? "",
                projectName: project?.name ?? Self.unknown,
                firstAt: firstAt, lastAt: lastAt,
                tokens: used.tokens, cost: used.cost, total: row.costUSD ?? 0,
                pricePendingModels: row.pendingModels)
        }
    }

    private var projectsById: [String: Project] {
        Dictionary((projects ?? []).map { ($0.id, $0) }) { first, _ in first }
    }
}

private extension Usage.Row {
    func asPath(id: String, label: String, place: String?, folder: String?) -> PathUsageRow {
        let used = breakdown
        return PacerUsageRow(
            id: id, label: label, subtitle: place,
            tokens: used.tokens, costParts: used.cost, cost: costUSD ?? 0,
            pricePendingModels: pendingModels,
            extra: PacerPathExtra(sessions: sessions, path: folder))
    }
}
