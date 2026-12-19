import Foundation
import SwiftData

/// Rewrites the git remotes an older Pacer stored as they were written,
/// passwords and tokens included (#681), to the form `GitRemoteAddress` gives
/// every new one.
///
/// Two columns hold a copy:
///
/// - `ProjectPathProbe.originURL`, which finds clones of one repository. Every
///   row is rewritten. Two projects whose addresses differed only in how they
///   were written then match, and the sibling pass of
///   `ProjectGitRootAutoAliaser` that follows merges them as it always merged
///   clones with the same address: listed under "Auto-detected" in Project
///   aliases, where deleting the entry gives the turns back
///   (`SamplePersister.separateSamples`), and never for a path someone
///   separated (`autoMergeRejected`, which this leaves alone).
/// - `ProjectMeta.colorSeed`, whose exact text decides a project's color. Only
///   a seed that may hold a credential is rewritten, and only that project
///   changes color, once.
///
/// Run once per `currentVersion` by the scan cycle, off the main thread and
/// after launch. Safe to run again: normalised addresses stay as they are.
@ScanActor
public enum StoredGitRemotes {
    /// Bump when a change to `GitRemoteAddress` should reach stored rows.
    static let currentVersion = "1"

    struct Counts: Equatable {
        var origins = 0
        var seeds = 0
    }

    /// Changes rows in `context` and leaves saving to the caller, so the
    /// version record commits with them.
    static func rewrite(in context: ModelContext) throws -> Counts {
        var counts = Counts()
        let probes = try context.fetch(FetchDescriptor<ProjectPathProbe>(
            predicate: #Predicate { $0.originURL != nil }))
        for probe in probes {
            guard let stored = probe.originURL else { continue }
            let address = GitRemoteAddress.normalized(stored)
            guard address != stored else { continue }
            probe.originURL = address
            // An address that cannot be read was read all the same: the next
            // cycle must not look for it again.
            probe.originBackfillAttempted = true
            counts.origins += 1
        }
        for meta in try context.fetch(FetchDescriptor<ProjectMeta>()) {
            guard let seed = meta.colorSeed, seed != meta.projectPath,
                  GitRemoteAddress.mayHoldCredentials(seed) else { continue }
            meta.colorSeed = GitRemoteAddress.normalized(seed) ?? meta.projectPath
            counts.seeds += 1
        }
        return counts
    }
}
