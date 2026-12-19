import Foundation
import PacerTestSandbox
import SwiftData
import Testing
@testable import PacerCore

/// What an update does to git remotes an older Pacer stored as written (#681).
@Suite("Stored git remotes")
struct StoredGitRemotesTests {

    @ScanActor
    @Test func originsAreRewrittenAndTokensAreGone() throws {
        let context = ModelContext(try Self.container())
        for (path, origin) in [
            ("/w/token", "https://alice:EXAMPLETOKEN@git.example.com/acme/api.git"),
            ("/w/ssh", "git@git.example.com:acme/web.git"),
            ("/w/done", "git.example.com/acme/docs"),
            ("/w/odd", "ext::ssh box.example %S /srv/git/api.git"),
            ("/w/none", nil),
        ] {
            context.insert(ProjectPathProbe(path: path, gitRoot: path, originURL: origin))
        }
        try context.save()

        #expect(try StoredGitRemotes.rewrite(in: context) == .init(origins: 3, seeds: 0))
        let probes = try context.fetch(FetchDescriptor<ProjectPathProbe>())
        let origins = Dictionary(uniqueKeysWithValues: probes.map { ($0.path, $0.originURL) })
        #expect(origins["/w/token"] == "git.example.com/acme/api")
        #expect(origins["/w/ssh"] == "git.example.com/acme/web")
        #expect(origins["/w/done"] == "git.example.com/acme/docs")
        // Not read again every cycle for an address it will not read either.
        #expect(origins["/w/odd"] == .some(nil))
        #expect(probes.first { $0.path == "/w/odd" }?.originBackfillAttempted == true)
        #expect(probes.first { $0.path == "/w/none" }?.originBackfillAttempted == false)

        #expect(try StoredGitRemotes.rewrite(in: context) == .init())
    }

    @ScanActor
    @Test func aColorSeedChangesOnlyWhenItHoldsACredential() throws {
        let context = ModelContext(try Self.container())
        for (path, seed) in [
            ("/w/token", "https://EXAMPLETOKEN@git.example.com/acme/api.git"),
            ("/w/unreadable", "https://alice:EXAMPLE/TOKEN@git.example.com/acme/api.git"),
            ("/w/ssh", "git@git.example.com:acme/web.git"),
            ("/w/path", "/w/older-path"),
            ("odd name", "odd name"),
        ] {
            context.insert(ProjectMeta(projectPath: path, colorSeed: seed))
        }
        try context.save()

        #expect(try StoredGitRemotes.rewrite(in: context) == .init(origins: 0, seeds: 2))
        let seeds = Dictionary(uniqueKeysWithValues: try context.fetch(FetchDescriptor<ProjectMeta>())
            .map { ($0.projectPath, $0.colorSeed) })
        #expect(seeds["/w/token"] == "git.example.com/acme/api")
        #expect(seeds["/w/unreadable"] == "/w/unreadable")
        #expect(seeds["/w/ssh"] == "git@git.example.com:acme/web.git")
        #expect(seeds["/w/path"] == "/w/older-path")
        #expect(seeds["odd name"] == "odd name")
    }

    /// The whole upgrade through the scan cycle: an ssh and an https clone,
    /// separate until now, merge once; the one someone had separated by hand
    /// stays separate; undoing the new merge sticks; and nothing moves after
    /// that.
    @ScanActor
    @Test func clonesThatNowMatchMergeOnceAndCanBeSeparated() async throws {
        let root = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("stored-remotes-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        func clone(_ name: String) throws -> String {
            let folder = root.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: folder.appendingPathComponent(".git"),
                                                    withIntermediateDirectories: true)
            return folder.path
        }
        let older = try clone("api"), newer = try clone("api-https"), apart = try clone("api-apart")
        // An empty history: what merges is the store's own rows.
        try FileManager.default.createDirectory(at: root.appendingPathComponent("claude/projects"),
                                                withIntermediateDirectories: true)

        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(ProjectPathProbe(path: older, gitRoot: older,
                                        originURL: "git@git.example.com:acme/api.git"))
        context.insert(ProjectPathProbe(path: newer, gitRoot: newer,
                                        originURL: "https://EXAMPLETOKEN@git.example.com/acme/api.git"))
        context.insert(ProjectPathProbe(path: apart, gitRoot: apart,
                                        originURL: "git@git.example.com:acme/api.git", autoMergeRejected: true))
        context.insert(ProjectDailyAggregate(projectPath: older, date: "2026-11-01",
                                             lastActive: Date(timeIntervalSince1970: 1_793_000_000)))
        context.insert(ProjectDailyAggregate(projectPath: newer, date: "2026-12-01",
                                             lastActive: Date(timeIntervalSince1970: 1_796_000_000)))
        try context.save()

        func coordinator() -> ScanCoordinator {
            ScanCoordinator(
                container: container,
                configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
                resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.appendingPathComponent("claude").path]))
        }
        func aliases() throws -> [String: String] {
            try ProjectPathAliasManager(context: ModelContext(container)).snapshot()
        }

        _ = try await coordinator().runOnce()
        #expect(try aliases() == [older: newer])
        let alias = try #require(try ModelContext(container).fetch(FetchDescriptor<ProjectPathAlias>()).first)
        #expect(alias.isAutoGenerated)
        let after = ModelContext(container)
        #expect(try after.fetch(FetchDescriptor<ProjectPathProbe>()).allSatisfy { $0.originURL == "git.example.com/acme/api" })
        let version = try after.fetch(FetchDescriptor<ClaudeCodeMeta>())
            .first { $0.key == ClaudeCodeMetaKey.gitRemoteVersion }?.value
        #expect(version == StoredGitRemotes.currentVersion)

        // Deleted in Project aliases, which flags the path.
        try ProjectPathAliasManager(context: ModelContext(container)).remove(sourcePath: older, rejectAutoMerge: true)
        for _ in 0..<2 {
            _ = try await coordinator().runOnce()
            #expect(try aliases().isEmpty)
        }
    }

    /// The manual half of the same promise: two clones someone merged by hand
    /// and later separated have the same remote, and stay separate.
    @ScanActor
    @Test func aMergeMadeByHandAndDeletedStaysDeleted() async throws {
        let context = ModelContext(try Self.container())
        for path in ["/w/api", "/w/api-copy"] {
            context.insert(ProjectPathProbe(path: path, gitRoot: path, originURL: "git.example.com/acme/api"))
        }
        let manager = ProjectPathAliasManager(context: context)
        try manager.upsert(sourcePath: "/w/api-copy", canonicalPath: "/w/api")
        try manager.remove(sourcePath: "/w/api-copy", rejectAutoMerge: true)

        _ = try await ProjectGitRootAutoAliaser(context: context).run(candidatePaths: [])
        #expect(try manager.snapshot().isEmpty)
    }

    private static func container() throws -> ModelContainer {
        try ModelContainer(for: ProjectPathProbe.self, ProjectPathAlias.self, ProjectMeta.self,
                           ProjectDailyAggregate.self, ClaudeCodeMeta.self,
                           configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }
}
