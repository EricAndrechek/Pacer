import PacerTestSandbox
import Foundation
@testable import PacerCore

/// The transcript lines and tree the metadata tests read (#275): the shapes
/// #275 names, written as Claude Code writes them (fields from a real tree,
/// values invented). Shared by `TranscriptMetadataTests` (the line scanner)
/// and `ArchiveMetadataTests` (both ingest paths into the archive, where
/// DuckDB is linked).
enum TranscriptMetadataFixtures {

    static let monitor: String = #"{"parentUuid":"p0","isSidechain":false,"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>bmx7q2k9a</task-id>\n<summary>Monitor event: \"watch the build\"</summary>\n<event>build 42 passed</event>\n</task-notification>"},"uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z","origin":{"kind":"task-notification","producer":"session-task","runId":"run-1"},"promptSource":"system","turnOrigin":"task_notification","entrypoint":"cli","sessionId":"s-main","sessionKind":"bg"}"#

    static let peer: String = #"{"type":"user","message":{"role":"user","content":"Can you check the deploy? é👍🏽"},"uuid":"11111111-2222-4333-8444-555555555552","timestamp":"2026-03-01T12:01:00.000Z","origin":{"kind":"peer","from":"uds:/tmp/cc-socks/abc.sock","name":"acme-manager","body":"Can you check the deploy?","fromMode":"prompting","hopChain":["x"]},"promptSource":"system","turnOrigin":"peer","isMeta":true,"sessionId":"s-main"}"#

    static let scheduled: String = #"{"type":"user","message":{"role":"user","content":"/loop check the queue"},"uuid":"11111111-2222-4333-8444-555555555553","timestamp":"2026-03-01T12:02:00.000Z","turnOrigin":"scheduled","scheduledTaskId":"31ec599a","scheduledFireId":"2a45d34d-0eac-48bf-8ca7-128ee590e6aa","wakeupSource":"loop_wakeup","isMeta":true,"promptSource":"system","sessionId":"s-main"}"#

    static let compaction: String = #"{"type":"user","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"role":"user","content":"This session is being continued from a previous conversation."},"uuid":"11111111-2222-4333-8444-555555555554","timestamp":"2026-03-01T12:03:00.000Z","sessionId":"s-main"}"#

    static let backgroundDone: String = #"{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>b1234abcd</task-id>\n<tool-use-id>toolu_01BG</tool-use-id>\n<output-file>/tmp/x.out</output-file>\n<status>completed</status>\n<summary>Background command \"make test\" completed (exit code 0)</summary>\n</task-notification>"},"uuid":"11111111-2222-4333-8444-555555555555","timestamp":"2026-03-01T12:04:00.000Z","turnOrigin":"task_notification","origin":{"kind":"task-notification"},"sessionId":"s-main"}"#

    static let agentFailed: String = #"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"<task-notification>\n<task-id>a0123456789abcdef</task-id>\n<status>failed</status>\n<summary>Agent \"Research\" failed: boom</summary>\n<result>nope</result>\n</task-notification>"}]},"uuid":"11111111-2222-4333-8444-555555555556","timestamp":"2026-03-01T12:05:00.000Z","sessionId":"s-main"}"#

    /// A notification whose tags carry text, not tokens: kept as `other`, with
    /// no status and no ids.
    static let oddNotification: String = #"{"type":"user","message":{"role":"user","content":"<task-notification>\n<status>it went fine, see log</status>\n<task-id></task-id>\n<summary>Workflow finished</summary>\n</task-notification>"},"uuid":"11111111-2222-4333-8444-555555555557","timestamp":"2026-03-01T12:06:00.000Z","sessionId":"s-main"}"#

    static let toolUse: String = #"{"type":"assistant","timestamp":"2026-03-01T12:07:00.000Z","requestId":"req_1","sessionId":"s-main","isSidechain":false,"message":{"id":"msg_1","model":"claude-opus-5-5","role":"assistant","content":[{"type":"tool_use","id":"toolu_01MCP","name":"mcp__acme_srv__list_things","input":{"query":"héllo","limit":3,"tags":["ab",{"k":"c\n"}]},"caller":{"type":"direct"}}],"stop_reason":"tool_use","usage":{"input_tokens":1,"output_tokens":2}}}"#

    static let toolResult: String = #"{"isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_01MCP","type":"tool_result","content":[{"type":"text","text":"abc"},{"type":"image","source":{"data":"AAAA"}},{"type":"text","text":"dé"}],"is_error":false}]},"uuid":"11111111-2222-4333-8444-555555555558","timestamp":"2026-03-01T12:07:01.000Z","toolUseResult":{"stdout":"abc","big":["x","y"]},"sessionId":"s-main"}"#

    static let toolUseBash: String = #"{"type":"assistant","timestamp":"2026-03-01T12:08:00.000Z","requestId":"req_2","sessionId":"s-main","message":{"id":"msg_2","model":"claude-opus-5-5","content":[{"type":"thinking","thinking":"hmm","signature":"sig"},{"type":"tool_use","id":"toolu_01BASH","name":"Bash","input":{"command":"ls -la"}}],"usage":{"input_tokens":1,"output_tokens":2}}}"#

    static let toolError: String = #"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01BASH","content":"permission denied\n","is_error":true}]},"uuid":"11111111-2222-4333-8444-555555555559","timestamp":"2026-03-01T12:08:01.000Z","sessionId":"s-main"}"#

    static let agentMeta: String = #"{"agentType":"general-purpose","description":"Research the secret thing","name":"secret-label","toolUseId":"toolu_01SPAWN","spawnDepth":2,"requestShape":"background","requestNonInteractive":true,"model":"sonnet","isBuiltIn":true,"isFork":false,"parentAgentId":"aparent0000000000","effort":"high","pickedEffortModel":"claude-opus-5-5","spawnedWithWorktree":true,"worktreePath":"/Users/u/secret/path","finished":true}"#

    /// A main transcript, and a subagent whose transcript replays two of the
    /// main lines (a fork does) and adds its own, with its `meta.json`.
    static func makeTree() throws -> (root: ClaudePathResolver.ResolvedRoot, dir: URL) {
        let dir = TestSandbox.root.appendingPathComponent("metadata-tree-\(UUID().uuidString)")
        let project = dir.appendingPathComponent("projects/-tmp-acme", isDirectory: true)
        let subagents = project.appendingPathComponent("s-main/subagents", isDirectory: true)
        try FileManager.default.createDirectory(at: subagents, withIntermediateDirectories: true)
        let main: [String] = [Self.monitor, Self.peer, Self.scheduled, Self.compaction, Self.toolUse,
                              Self.toolResult, Self.backgroundDone]
        try Data((main.joined(separator: "\n") + "\n").utf8)
            .write(to: project.appendingPathComponent("s-main.jsonl"))
        let ownStart = #"{"type":"user","isSidechain":true,"agentId":"a0123456789abcdef","message":{"role":"user","content":"Do the research"},"uuid":"22222222-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:10:00.000Z","sessionId":"s-main"}"#
        let sub: [String] = [Self.toolUse, Self.peer, ownStart]
        try Data((sub.joined(separator: "\n") + "\n").utf8)
            .write(to: subagents.appendingPathComponent("agent-a0123456789abcdef.jsonl"))
        try Data(Self.agentMeta.utf8).write(to: subagents.appendingPathComponent("agent-a0123456789abcdef.meta.json"))
        let root = ClaudePathResolver.ResolvedRoot(
            root: dir, projectsDirectory: dir.appendingPathComponent("projects", isDirectory: true))
        return (root, dir)
    }


    static func write(_ lines: [String], to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data((lines.joined(separator: "\n") + "\n").utf8).write(to: url)
    }

    /// `line` with its timestamp, session and sidechain changed: how a
    /// resumed session or a fork writes a replayed copy.
    static func replayed(_ line: String, at stamp: String? = nil, session: String? = nil) -> String {
        var out = line
        if let stamp, let range = out.range(of: #""timestamp":"[^"]*""#, options: .regularExpression) {
            out.replaceSubrange(range, with: "\"timestamp\":\"\(stamp)\"")
        }
        if let session, let range = out.range(of: #""sessionId":"[^"]*""#, options: .regularExpression) {
            out.replaceSubrange(range, with: "\"sessionId\":\"\(session)\"")
        }
        return out
    }

    /// Every shape both ingest paths must read alike: the main transcript
    /// with every fixture and one line logged twice; a resumed session that
    /// replays three of its lines, one of them earlier than the original; a
    /// subagent and a workflow agent with their metas, replaying lines of
    /// their own; and a fuller copy under a hidden directory, which neither
    /// path reads.
    static func makeFullTree() throws -> (root: ClaudePathResolver.ResolvedRoot, dir: URL) {
        let dir = TestSandbox.root.appendingPathComponent("metadata-full-\(UUID().uuidString)")
        let project = dir.appendingPathComponent("projects/-tmp-acme", isDirectory: true)
        let main: [String] = [monitor, peer, scheduled, compaction, backgroundDone, agentFailed,
                              oddNotification, toolUse, toolResult, toolUseBash, toolError, scheduled]
        try write(main, to: project.appendingPathComponent("s-main.jsonl"))
        let resumed: [String] = [
            replayed(monitor, session: "s-resumed"),
            // Earlier than the original: this copy is the one kept.
            replayed(peer, at: "2026-03-01T12:00:59.700Z", session: "s-resumed"),
            replayed(toolResult, at: "2026-03-01T12:07:01.300Z", session: "s-resumed"),
        ]
        try write(resumed, to: project.appendingPathComponent("s-resumed.jsonl"))
        let subagents = project.appendingPathComponent("s-main/subagents", isDirectory: true)
        let ownStart = #"{"type":"user","isSidechain":true,"agentId":"a0123456789abcdef","message":{"role":"user","content":[{"type":"text","text":"Do the research"},{"type":"image","source":{}}]},"uuid":"22222222-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:10:00.000Z","sessionId":"s-main"}"#
        let ownUse = #"{"type":"assistant","isSidechain":true,"agentId":"a0123456789abcdef","timestamp":"2026-03-01T12:10:05.000Z","requestId":"req_9","sessionId":"s-main","message":{"id":"msg_9","content":[{"type":"tool_use","id":"toolu_01SUB","name":"Read","input":"just a string"},{"type":"tool_use","id":"toolu_01SUB2","name":"mcp__github__get_file","input":null,"caller":{"type":"code_execution"}}]}}"#
        try write([toolUse, peer, ownStart, ownUse],
                  to: subagents.appendingPathComponent("agent-a0123456789abcdef.jsonl"))
        try Data(agentMeta.utf8).write(to: subagents.appendingPathComponent("agent-a0123456789abcdef.meta.json"))
        let workflow = subagents.appendingPathComponent("workflows/wf_run1", isDirectory: true)
        let workflowStart = #"{"type":"user","isSidechain":true,"agentId":"wfa000000000000001","message":{"role":"user","content":"Fill the table"},"uuid":"33333333-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:20:00.000Z","sessionId":"s-main"}"#
        try write([workflowStart], to: workflow.appendingPathComponent("agent-wfa000000000000001.jsonl"))
        try Data(#"{"agentType":"workflow-subagent","inWorkflowRun":true}"#.utf8)
            .write(to: workflow.appendingPathComponent("agent-wfa000000000000001.meta.json"))
        let hidden = project.appendingPathComponent(".trash", isDirectory: true)
        try write([replayed(peer, at: "2026-03-01T11:00:00.000Z"), toolUseBash],
                  to: hidden.appendingPathComponent("old.jsonl"))
        let root = ClaudePathResolver.ResolvedRoot(
            root: dir, projectsDirectory: dir.appendingPathComponent("projects", isDirectory: true))
        return (root, dir)
    }

    /// A tree whose free-form labels are far over the cap, with multi-scalar
    /// characters straddling it: both ingest paths must keep the same first 64.
    static func makeLongLabelTree() throws -> (root: ClaudePathResolver.ResolvedRoot, dir: URL) {
        let dir = TestSandbox.root.appendingPathComponent("metadata-long-\(UUID().uuidString)")
        let project = dir.appendingPathComponent("projects/-tmp-acme", isDirectory: true)
        let long = String(repeating: "x", count: 62) + "👍🏽é" + String(repeating: "y", count: 200)
        let turn = #"{"type":"user","message":{"role":"user","content":"hi"},"uuid":"44444444-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z","entrypoint":"\#(long)","promptSource":"\#(long)","turnOrigin":"\#(long)","scheduledTaskId":"\#(long)","wakeupSource":"\#(long)","origin":{"kind":"\#(long)"},"sessionId":"s-long"}"#
        let use = #"{"type":"assistant","timestamp":"2026-03-01T12:00:05.000Z","requestId":"req_1","sessionId":"s-long","message":{"id":"msg_1","content":[{"type":"tool_use","id":"toolu_L","name":"mcp__\#(long)__tool","input":{},"caller":{"type":"\#(long)"}}]}}"#
        let agent = project.appendingPathComponent("s-long/subagents", isDirectory: true)
        let start = #"{"type":"user","isSidechain":true,"agentId":"a0123456789abcdef","message":{"role":"user","content":"go"},"uuid":"44444444-2222-4333-8444-555555555552","timestamp":"2026-03-01T12:01:00.000Z","sessionId":"s-long"}"#
        try write([turn, use], to: project.appendingPathComponent("s-long.jsonl"))
        try write([start], to: agent.appendingPathComponent("agent-a0123456789abcdef.jsonl"))
        try Data(#"{"agentType":"\#(long)","effort":"\#(long)","model":"\#(long)"}"#.utf8)
            .write(to: agent.appendingPathComponent("agent-a0123456789abcdef.meta.json"))
        let root = ClaudePathResolver.ResolvedRoot(
            root: dir, projectsDirectory: dir.appendingPathComponent("projects", isDirectory: true))
        return (root, dir)
    }
}
