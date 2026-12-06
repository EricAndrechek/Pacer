import Foundation

/// Reads a subagent's `agent-<id>.meta.json` (#275), the file Claude Code
/// writes beside each subagent transcript:
///
///     <project>/<session>/subagents/agent-<id>.jsonl
///     <project>/<session>/subagents/agent-<id>.meta.json
///     <project>/<session>/subagents/workflows/<run>/agent-<id>.jsonl   (and its .meta.json)
///
/// On a real tree every subagent transcript had one (8,820 of 8,820, and 319
/// workflow agents). Its fields, as written there: `agentType`, `model`,
/// `isFork`, `isBuiltIn`, `spawnDepth`, `requestShape`,
/// `requestNonInteractive`, `toolUseId`, `parentAgentId`, `effort`,
/// `pickedEffortModel`, `spawnedWithWorktree`, `inWorkflowRun`; and
/// `description`, `name`, `worktreePath`, `worktreeBranch`,
/// `inheritedWorktreePath`, `workflowPhase` and `cwd`, which are text or
/// paths and are never read. `finished`, `stoppedByUser` and
/// `worktreeCleanlyRemoved` are written when the agent ends, up to minutes
/// after its last transcript line, so a row read during the run would lack
/// them; they are left out rather than recorded on some rows only.
///
/// One reader for both ingest paths: the line scanner reads a transcript's
/// meta when it opens the transcript, the bulk importer every one beside a
/// transcript it reads.
public enum AgentMetaReader {

    /// The meta file beside a subagent or workflow transcript at `path`.
    public static func metaPath(forTranscript path: String) -> String? {
        guard path.hasSuffix(".jsonl") else { return nil }
        return String(path.dropLast(6)) + ".meta.json"
    }

    /// The row the meta beside `transcript` holds; nil when the transcript
    /// isn't a subagent's or a workflow's (`fileKind`), there is no meta, or
    /// it doesn't read as an object.
    public static func row(forTranscript transcript: String, fileKind: String?) -> AgentRow? {
        guard fileKind == "subagent" || fileKind == "workflow",
              let meta = metaPath(forTranscript: transcript),
              let data = FileManager.default.contents(atPath: meta)
        else { return nil }
        return row(metaJSON: data, transcript: transcript, fileKind: fileKind)
    }

    /// The row a meta file's bytes hold, for the transcript at `transcript`.
    public static func row(metaJSON data: Data, transcript: String, fileKind: String?) -> AgentRow? {
        let parts = transcript.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        guard let file = parts.last else { return nil }
        var stem = file.hasSuffix(".jsonl") ? String(file.dropLast(6)) : file
        if stem.hasPrefix("agent-") { stem = String(stem.dropFirst(6)) }
        guard !stem.isEmpty else { return nil }
        var row = AgentRow(agentId: stem)
        row.fileKind = fileKind
        // `<session>/subagents/…`: the session is the folder `subagents` sits
        // in; a workflow's run is the folder below `workflows`.
        if let s = parts.lastIndex(of: "subagents"), s > 0 {
            row.sessionId = parts[s - 1]
            if fileKind == "workflow", s + 2 < parts.count, parts[s + 1] == "workflows" {
                row.workflowRunId = parts[s + 2]
            }
        }
        let read: Bool = data.withUnsafeBytes { buffer in
            guard var r = JSONBytes(buffer), r.enterObject() else { return false }
            while let key = r.nextKey() {
                switch r.decode(key) {
                case "agentType": row.agentType = TranscriptMetadataExtractor.label(r.text())
                case "model": row.requestedModel = TranscriptMetadataExtractor.label(r.text())
                case "isFork": row.isFork = r.bool()
                case "isBuiltIn": row.isBuiltIn = r.bool()
                case "spawnDepth": row.spawnDepth = r.integer()
                case "requestShape": row.requestShape = TranscriptMetadataExtractor.label(r.text())
                case "requestNonInteractive": row.requestNonInteractive = r.bool()
                case "toolUseId": row.toolUseId = r.text()
                case "parentAgentId": row.parentAgentId = r.text()
                case "effort": row.effort = TranscriptMetadataExtractor.label(r.text())
                case "pickedEffortModel": row.pickedEffortModel = TranscriptMetadataExtractor.label(r.text())
                case "spawnedWithWorktree": row.spawnedWithWorktree = r.bool()
                case "inWorkflowRun": row.inWorkflowRun = r.bool()
                default: r.skipValue()
                }
            }
            return !r.failed
        }
        return read ? row : nil
    }
}
