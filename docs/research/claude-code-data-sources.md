# What Claude Code itself tells us: measured, not assumed

**Measured 2026-12-18 on Claude Code 2.1.352**, in throwaway Linux containers
(`node:22`, arm64), each logged in only with a `claude setup-token`, on three
real accounts: an idle Team account with a five-hour window, an Ultra account
in heavy use (no five-hour window), and an Ultra account at its weekly limit.
Every claim below was checked against saved samples. It supersedes the
statusline and OpenTelemetry sections of
[`realtime-mechanisms.md`](realtime-mechanisms.md) (May 2026, from the docs,
not measured).

Read this before designing any ingest path that does not go through the
JSONL transcripts or `/api/oauth/usage`, and before trusting a whole-percent
reading near a safe limit.

## The short version

| Need | Source | Setup-token login | When it arrives |
| --- | --- | --- | --- |
| Tokens and cost per request, cache tiers split | the transcript | works | 0.1–0.6 s after the answer, with Pacer's daemon watching |
| The same of requests that no transcript has, and how long answers took | OpenTelemetry `claude_code.api_request` (OTLP push) | works | one export interval after the answer (5 s; 0.3–1.5 s measured with 1 s), `-p` included; whatever is left flushes at exit |
| Tools, subagents, API errors | OpenTelemetry events | works | the same |
| 5h / 7d limits, per-model limits **and the organization id** | a Claude Code plugin (hooks module) | works, interactive, `-p` and SDK | each response |
| 5h / 7d limits | statusline `rate_limits`; headless `rate_limit_event` | works | on each render / each response |
| Per-model weekly limits | headless `rate_limit_event.usageScopes` | works | each response |
| Session name, folder, transcript, prompt-cache state | statusline | works | each render |
| Other accounts' room, readings while nothing runs | `/api/oauth/usage` | **403** | polled |
| History before setup, reconciliation, ground truth | JSONL transcripts | works | backfill |

Command hooks carry no usage or limit data at all; a plugin's hooks module does
(next section but one).

## `/api/oauth/usage` refuses setup tokens

A `claude setup-token` value gets **HTTP 403 `permission_error`: "OAuth token
does not meet scope requirement user:profile"** (first seen 2026-06-19,
re-confirmed 2026-12-18 on two accounts). The token is `user:inference` only.
A box that logs in with one cannot be polled; it can only be read through
Claude Code's own outputs below.

## Limit readings

### Statusline (`statusLine` command, stdin JSON)

- `rate_limits.five_hour` / `rate_limits.seven_day`, each
  `{used_percentage, resets_at}`: **an integer percent**, `resets_at` in epoch
  seconds. A plan with no five-hour window (Ultra) sends only `seven_day`.
- **The first render of a session has no `rate_limits`**; the second has it,
  even before any prompt (Claude Code makes a startup request).
- At the limit: `used_percentage: 100`.
- No per-model (scoped) limits.

### Headless (`claude -p … --output-format stream-json --verbose`)

One `{"type":"rate_limit_event","rate_limit_info":{…}}` per response:

- `status` (`allowed` / `rejected`), `rateLimitType` (which window binds),
  `resetsAt`, `overageStatus`, `overageDisabledReason`, `isUsingOverage`.
- `unifiedWindows.<five_hour|seven_day>.{utilization, resetsAt, status}`:
  **`utilization` is a fraction with two decimals** (0.46 = 46%). At the limit
  a window also carries `surpassedThreshold: 1`. Fable requests add
  `seven_day_overage_included` (`7d_oi` in the headers): the same limit as the
  scope they claim, with the same utilization and reset (heard on 2026-12-19).
- `usageScopes`: per-model weekly limits keyed by an opaque 12-hex scope id.
  The scope of the request's own model appears as
  `claimed: {usage_scope, utilization, resets_at, at_limit}`; every other
  scope sits under `others`. **Claude Code has no id-to-name table** (its
  bundle says the data comes from the `anthropic-ratelimit-unified-usage-scopes`
  response header, and the names from claude.ai's organization usage
  endpoint, which Pacer cannot use). Map an id to a model by which model's
  requests claim it.
  Fable's id was the same on two different accounts, so the ids look global
  per model, not per account.
- `fastWeeklyPace: {utilization, resetsAt}` appeared on the active Ultra
  account (absent at the limit). Meaning not yet established.
- The `result` event carries `usage` with `cache_creation.ephemeral_5m_input_tokens`
  / `ephemeral_1h_input_tokens`, `modelUsage` per model and `total_cost_usd`.

### Behaviours that matter for gating

- **All sources agree at whole percents.** 7d 45→46% on the active account and
  5h 0→2% on the Team account read the same in the headless event, the
  statusline and Pacer's own `/api/oauth/usage` reading, with identical reset
  times.
- **Claude Code's figure trails `/api/oauth/usage` by one point** when the
  value is not whole: 48 vs 49 on 7d and 2 vs 3 on Fable, at the same time.
  The header looks floored and the endpoint rounded up; the raw value is not
  exposed by either. Treat a reading from Claude Code as up to one point low
  near a safe limit.
- **A response's `rate_limit_event` shows usage from before that response.**
  The effect of a request appears on the next call. On the Team account about
  26k output tokens moved 5h by one point.
- **Nothing finer than 1% is exposed.** Pacer's live meter (46.3 → 46.6 over
  the same stretch) is the only sub-point estimate, and it needs token counts.
- **The statusline renders on events, not a timer**: startup, prompts, replies,
  cost changes, renames. An idle session rendered nothing for 135 s.

### At the limit

- Headless: `status: "rejected"`, `unifiedWindows.<w>.status: "rejected"` with
  `surpassedThreshold: 1`; `result` has `is_error: true`,
  `api_error_status: 429`, `api_error: "usage_limit_reached"`, text
  "You've hit your weekly limit · resets <date>, <time> (UTC)". No retry,
  0.2–0.4 s, exit code 1, no tokens used.
- OpenTelemetry: one `claude_code.api_error`, `status_code: 429`, `attempt: 1`,
  a generic message that does not name the window.
- `usageScopes.<id>.at_limit` stayed `false`: do not use it to detect a limit.
- **The account-wide week rejects every model**, Fable included, with Fable's
  own scope at 1%.
- Interactive Claude Code offers **"Wait here, then continue automatically at
  <reset>"** (and "Stop and wait for limit to reset"). Pacer's resume work
  (#262) should build on that, not duplicate it.

## Session metadata (statusline)

`session_id`, `session_name` (set by `claude -n`, updated live by `/rename`),
`prompt_id`, `transcript_path`, `cwd`, `workspace.{current_dir,project_dir,added_dirs}`,
`scratchpad_dir`, `model.{id,display_name}`, `effort.level`, `thinking.enabled`,
`fast_mode`, `output_style.name`, `version`, `cost.{total_cost_usd,total_duration_ms,total_api_duration_ms,total_lines_added,total_lines_removed}`,
`context_window.{total_input_tokens,total_output_tokens,context_window_size,used_percentage,remaining_percentage}`,
`context_window.current_usage.{input_tokens,output_tokens,cache_creation_input_tokens,cache_read_input_tokens}`
(the last request only, cache write not split by tier), `exceeds_200k_tokens`
(the long-context price tier), and `prompt_cache.{warm,caching_observed,ttl,expires_at,requests,misses,expected_rebuilds,hit_ratio,cache_write_tokens,miss_recache_tokens,last_miss_at,last_miss_cause,miss_causes,recache_tokens_if_cold}`
(what #232 needs). No git information.

The statusline is not a per-request ledger: it renders only in interactive
sessions and shows cumulative session figures plus the last request.

## A plugin sees limits, and the account unless an organization is in charge

A Claude Code plugin whose `hooks/hooks.json` names a hooks module runs inside
Claude Code. Measured on 2.1.352, with the module posting to a Unix socket
(`$.http.fetch` with `socketPath`):

- **`http.fetch`** (raised for the engine's own requests): after `next(e)`, the
  response headers hold `anthropic-organization-id`,
  `anthropic-ratelimit-unified-{5h,7d}-{utilization,reset,status}` and
  `…-usage-scopes`. The Authorization header reads `[redacted]`.
- **`session.measure`** / `$.session.usage()`: the statusline's numbers
  (`rateLimits: [{kind, percentUsed, resetsAt}]`).
- **Not with a Team or Enterprise login, nor with any managed setting**, even one
  that has nothing to do with plugins; an empty managed file does not count
  (2.1.321 and 2.1.353, 2026-12-18). There Claude Code has a built-in plugin
  (`cc-plugin-sec-default@builtin`) that keeps the model's answers from the
  plugins a person added: `http.fetch` is not raised for them, however the plugin
  is loaded. Seen with invented logins of each plan, whose type is in
  `.credentials.json`, against a stand-in for the API. The measurements
  below, with setup tokens, found the headers on a Team login too: probably
  because such a token does not say which plan it is for.
- **`session.measure` is raised there all the same**, with `rateLimits`, once
  after each answer, between the tool calls of a long turn too, and after a
  refusal (100 %). `changed` then has `cost` or `rateLimits`. Nothing is raised
  while a session is idle, or when it is continued. A handler that waits for its
  file to be written had it written before `claude -p` ended, 15 times of 15 in
  both versions.
- **Works in** plain-text `claude -p`, interactive sessions, and the TypeScript
  and Python Agent SDKs with their default settings. The organization id matched
  Pacer's own account id (compared by hash) on a Team and an Ultra login.
- **Loads from one settings entry**: `env.CLAUDE_CODE_PLUGIN_DIRS` in
  `~/.claude/settings.json` (also from a marketplace, or a folder under
  `~/.claude/skills`). No question on screen; a user's own statusline still ran.
  Not used: under managed settings with `disableSideloadFlags`, that variable
  makes Claude Code end at its start with an error (2.1.321, 2.1.353). Setup
  uses a marketplace that is a folder (`core/docs/setup.md`), which at worst
  loads nothing.
- **Cost:** startup 512 ms without, 507 to 517 ms with (12 runs each). Streaming
  unchanged: time per piece 28.4 ms without, 25.9 ms with (12 runs each).
- **Failure:** with the receiver stopped or the plugin folder missing, output
  and exit code were unchanged. A module with a syntax error wrote 131 bytes to
  stderr and the run succeeded.
- **Does not load** with `--bare`, safe mode, or SDK `settingSources: []`. The
  SDK's init message lists the plugin's name. The oldest version that supports
  modules is not known, nor is the behaviour at a limit (429).

What still works where (interactive and `-p` runs, 2.1.352):

| Session | Statusline | Plugin | OpenTelemetry, transcript |
| --- | --- | --- | --- |
| normal | yes (not `-p`) | yes | yes |
| `-p` in an untrusted folder | no | yes | yes |
| safe mode | no | no | yes |
| managed: `allowManagedHooksOnly` or `disableAllHooks` | no | no | yes |
| managed: `strictKnownMarketplaces: []` | yes (not `-p`) | no | yes |
| Team or Enterprise login, or managed settings that forbid no plugin | yes (not `-p`) | two limits, no account | yes |
| `--bare` | runs, without limits | no | no (no subscription login) |

An interactive session in an untrusted folder does not start until it is
accepted. A plugin with only a hooks module adds nothing to the context
(`/context` identical on and off). `/context` alone in a fresh `-p` run can show
a 400k window; real runs used 1M with and without the plugin (15 of 15).

Also checked, and not usable: OpenTelemetry raw bodies and the traces beta (no
headers); `ANTHROPIC_LOG=debug` (prints headers to stdout); `claude -p
"/usage"` (session cost only); `ANTHROPIC_BASE_URL` through a local proxy
(works, but a stopped proxy hangs Claude Code and the token passes through it).

### Which account a setup token belongs to

- The organization id above is the reliable answer.
- `~/.claude/policy-limits.json.signature.json` also names it (`aud` in a
  signed token, rewritten each run), but the last login to run wins: on a Mac
  with several logins it named a different account from the active one.
- The token itself says nothing: `sk-ant-oat01-`, 86 base64url characters (64
  random-looking bytes), `-`, a CRC32 of what precedes it, `AA`. The checksum
  can catch a badly pasted token.

## OpenTelemetry

Enable with `CLAUDE_CODE_ENABLE_TELEMETRY=1`, `OTEL_METRICS_EXPORTER=otlp`,
`OTEL_LOGS_EXPORTER=otlp`, `OTEL_EXPORTER_OTLP_ENDPOINT`, and the export
intervals (`OTEL_LOGS_EXPORT_INTERVAL`, `OTEL_METRIC_EXPORT_INTERVAL`, in ms).

- **Interactive sessions stream live over OTLP** (http/protobuf, the default
  settings otherwise): each event reached a collector ~2 s after its action (the
  transcript is sooner, see "As a source of Pacer's"),
  batched per export tick; nothing was held to exit. `-p` streams the same way:
  in a 21 s run, three of four `api_request` events arrived before it ended.
  A run shorter than the export interval sends everything at exit. With *console* exporters inside the terminal UI only
  `user_prompt` and the metrics appeared, and only at exit: an artifact of the
  console exporter, not of Claude Code.
- Events (`claude_code.<name>`): `user_prompt` (length; text only with
  `OTEL_LOG_USER_PROMPTS=1`), `api_request`, `assistant_response`,
  `tool_decision` (`decision`, `source`, `tool_name`, `tool_use_id`,
  `permission_mode`, `request_id`), `tool_result` (`duration_ms`, `success`,
  sizes; parameters with `OTEL_LOG_TOOL_DETAILS=1`), `subagent_completed`,
  `api_error` (`status_code`, `error`, `attempt`, `model`, `request_id`),
  plus plugin, hook and managed-settings events.
- **`api_request`** carries `input_tokens`, `output_tokens`,
  `cache_read_tokens`, `cache_creation_tokens`, **`cache_creation_5m_tokens`,
  `cache_creation_1h_tokens`**, `cost_usd`, `cost_usd_micros`, `duration_ms`,
  `ttft_ms`, `request_id`, `client_request_id`, `cache_outcome`, `cache_ttl`,
  `model`, `canonical_model`, `effort`, `speed`, `context_window_size`, and for
  a subagent's requests `agent_id` and `agent.name`.
- Every event: `session.id`, `prompt.id`, `event.sequence`, `event.timestamp`,
  `user.id`, `terminal.type`, service and OS attributes.
- Metrics: `claude_code.session.count`, `cost.usage`, `token.usage` (`type`:
  input / output / cacheRead / cacheCreation; no 5m/1h split),
  `active_time.total`; `query_source` is `main`, `subagent` or `auxiliary`.
- **`OTEL_RESOURCE_ATTRIBUTES=key=value` appears on every event and metric**:
  a way to tag a host or project.
- **No rate-limit utilization anywhere in OpenTelemetry**, and no cwd, project
  or session name: join on `session.id` (statusline, or the transcript path).
- A request at startup on a small model appears before any prompt.
- **Nothing in OpenTelemetry names the account.** `user.id` is random per install (the same
  login gave two values in two fresh containers). With a setup token, `claude
  auth status --json`, `~/.claude.json` and stream-json name no account,
  organization or email either; a plugin does (above).

### As a source of Pacer's: the four questions

Measured 2026-12-18 on **2.1.321 and 2.1.353** (the newest) in the same kind of
container: behaviour, time and refusals against a stand-in for the Messages API on the
same machine (15 rounds each), names and tokens with 20 real Haiku requests.

**1. `http/json` works**, so no protobuf is needed. One `POST` with
`Content-Type: application/json` and a `Content-Length` per export; 21 events were
33 kB. Counts are JSON numbers (`intValue`), also where the OTLP specification has texts.

**2. A receiver that is not there costs nothing. One that hangs costs `claude -p` two
seconds at its end.** In every case the exit code was 0, standard error was empty and an
interactive session showed nothing about it.

| `claude -p`, median ms from start to end | 2.1.321 | 2.1.353 |
| --- | --- | --- |
| telemetry off | 508 | 415 |
| a receiver that takes it | 491 | 417 |
| nobody listens | 477 | 410 |
| it answers 401 | 499 | 397 |
| it answers 500, 503 | 504, 454 | 392, 369 |
| it takes the message and never answers, or after 3 s | ~2450 | ~2440 |
| the same with `OTEL_EXPORTER_OTLP_LOGS_TIMEOUT=250` | 793 (535 without telemetry) | 696 (421) |
| connections are not even accepted | 2487 | 2409 |

Only `CLAUDE_CODE_OTEL_SHUTDOWN_TIMEOUT_MS` shortens the last one, and it also cuts the
person's own exporters short. A proxy from `HTTP_PROXY` is never used for 127.0.0.1.

**3. What no transcript has.** In a short interactive session half of the requests:

| `query_source` | When | Tokens seen |
| --- | --- | --- |
| `quota_check` | at the start (2.1.353, not 2.1.321) | 8 in, 1 out |
| `generate_session_title` | after the first prompt | ~1,200 in, 16 out |
| `web_fetch_apply` | for each page fetched | ~270 in, ~100 out |
| `prompt_suggestion` | after an answer | ~30,000 cache read, ~540 in, ~45 out |
| `compact` | at `/compact` | ~30,000 cache read, ~1,900 in, 670–885 out |

Also without a trace in a transcript: everything under `--no-session-persistence`, and an
answer whose stream broke and that was asked for again.

- Each had a `request_id` like any other. The requests that are in a transcript too had
  the same id there, and **all five kinds of tokens were equal** (11 of 11, a subagent's
  included). `prompt.id` is the transcript's `promptId`, `session.id` its `sessionId`.
- **An answer that the person interrupts**: the transcript keeps `output_tokens` as it was
  when the answer began, such as 1. Telemetry since 2.1.349 has `request_status:
  "cancelled"` and an estimate of what had arrived (33 for 20 words); 2.1.321 sends
  nothing. `"failed"` is the same for a stream that broke.
- `api_error` comes once, for the last attempt, with the `request_id` of the transcript's
  note about it. The attempts before it are only in the transcript. One without a
  connection has no `request_id` in either.
- The time of an event is when the answer ended, 6 to 12 ms after the transcript's last
  line about it and up to a second after its first. Errors can have the very same
  millisecond in both.
- **It is not sooner than the transcript** for what both have: Pacer's daemon has a new
  line in 0.3–0.4 s, and an event waits for the next export, 5 s by default and
  `OTEL_LOGS_EXPORT_INTERVAL` otherwise.

Text that a person wrote, or that could be, is in `user_prompt` (`prompt`),
`tool_decision` and `tool_result` (`tool_parameters`, `tool_input`), `assistant_response`
(`response`), the raw bodies, the `error` of `api_error`, `agent.name`, `skill.name` and
their like with `OTEL_LOG_TOOL_DETAILS=1`, and in `OTEL_RESOURCE_ATTRIBUTES`. With a full
login events also carry `user.email`, `user.account_uuid` and `organization.id` (from the
documentation, not seen here). `query_source` is `agent:custom` for an agent of the
person's own.

**4. Other people's settings.**

- **Nothing that Claude Code starts inherits `OTEL_*`**: not Bash, not hooks, not MCP
  servers, also when the variables came from the person's shell (2.1.260 to 2.1.353).
  Only `CLAUDE_CODE_ENABLE_TELEMETRY` is passed on, which nothing else reads.
- The variables that name logs (`OTEL_EXPORTER_OTLP_LOGS_*`) leave a person's metrics and
  traces where they were. Their general `OTEL_EXPORTER_OTLP_HEADERS` and `_COMPRESSION`
  apply to what Pacer gets as well, unless the ones for logs say otherwise.
- `CLAUDE_CODE_ENABLE_TELEMETRY=1` would wake an `OTEL_METRICS_EXPORTER` that lies unused
  in somebody's shell. `OTEL_METRICS_EXPORTER=none` beside it keeps it asleep.
- Managed settings win. Telemetry off: nothing arrives. Their own collector for logs:
  everything goes there, as before.
- **The person's settings go before their shell.** With Pacer's variables in the settings, a
  collector that only a shell names gets nothing more: no logs, and no metrics either, as
  `OTEL_METRICS_EXPORTER` is there as `none`.
- A project's own `.claude/settings.json` has no say: `claude -p` did not use its exporter
  and endpoint, with or without Pacer's variables (2.1.321, 2.1.353, in a folder marked as
  trusted). With Pacer's, neither did it use those in `settings.local.json` (2.1.353).
- Claude Code keeps the mode of `settings.json` (600) when it writes the file itself, and
  Pacer's variables in it.
- **The one case that does harm:** managed settings that send *metrics* to a collector
  through the general endpoint. `OTEL_LOGS_EXPORTER=otlp` in the person's settings then
  sends the event log there too, to somebody who did not ask for it, with Pacer's token if
  no header of theirs replaces it. So Pacer turns telemetry on only where neither the
  managed settings nor the person's name an exporter or an endpoint.

What `pacer setup` writes follows from this: `core/docs/telemetry.md`.

**With Pacer's daemon behind it** (2.1.353, a real session of 8 Haiku requests, beside a
transcript): the 6 requests in both had the same id, 5 had equal tokens, and the sixth was
interrupted (output 2 in the transcript, an estimate of 1,313 in telemetry). Two were only in
telemetry. With `OTEL_LOGS_EXPORT_INTERVAL=1000` an event was stored 0.3 to 1.5 s after its
answer ended, the transcript's line after 0.1 to 0.6 s. `claude -p` took as long as without
telemetry, also with the daemon gone or another token (medians of 12: 404 ms off, 383 on, 418
gone, 402 another token).

**Older versions** name their events and the scope alike. 2.0.50 and 2.1.100 give no
`request_id`, so nothing could be told apart from the transcript, and 2.1.200 does. Before that
all numbers were texts.

## Hooks

Stop, PostToolUse, UserPromptSubmit and SessionStart payloads carry session
metadata, tool input and output, `transcript_path`, `cwd`, `model`,
`effort`, `permission_mode`, `last_assistant_message`, and `context_window`
(size only). **No tokens, cost or limits.**

## A statusline step: the bar it has to meet

Claude Code runs the statusline command on every render of every interactive
session, through a shell. A slow command there showed up machine-wide: a
script statusline (a JavaScript tool under `bun`, plus `git` and shell
children) cost tens to hundreds of milliseconds per render, about 27 CPU-seconds
a minute at 20 sessions, and stalled terminals. Anything Pacer puts on that
path is held to the standard below.

### Requirements (owner, 2026-12-18)

- Its own work takes microseconds, blocks on nothing, and allocates nothing
  per render.
- **It fails safe.** A broken or half-updated Pacer, a misconfiguration,
  malformed JSON, new or reorganised fields: in every case the user's own
  statusline gets the exact bytes Claude Code sent, at once, and nothing is
  printed in its place.
- Problems are recorded off the path (the daemon reports them, deduplicated on
  the device), never from the statusline process itself.

### What the cost floor is (measured on Apple silicon, macOS 27)

From an earlier project that took a native statusline to the floor, with
instructions retired as the measure (`proc_pid_rusage(RUSAGE_INFO_V6)` read
from the zombie after `posix_spawn`; cv 0.1–1 %, where CPU and wall time
moved 10–30 % with load):

- **Any process costs about 9.15 M instructions**: an arm64 program that only
  calls `write` and `exit`, under dyld. macOS refuses static executables
  ("Bad executable"), so dyld and libSystem are always paid.
- Rust with `std`: 17.6 M, because std pulls about 50 dyld imports at about
  50 k instructions each. Rust `#![no_std]` with 21 imports and the rest
  looked up with `dlsym` on first use: 12.4 M. An empty Go `main`: 16.5 M.
  C and Zig came within 4 % of Rust once imports and syscalls were cut, so
  the language stops mattering there.
- Wall time for launching a process on the owner's Mac: about 0.8 ms
  (`/usr/bin/true`); a shell: about 3.1 ms (`sh -c :`).
- What else made measurable differences: no child processes (reading `.git`
  in-process instead of running `git` cut total CPU 2–3×); a NEON 16-byte
  prefilter before any JSON scanning (about 20× fewer instructions on a large
  transcript); incremental offsets instead of rescans; state in shared memory
  with seqlocked slots and a compare-and-swap claim, so concurrent sessions
  start at most one refresh and a render writes no file and fires no FSEvents;
  slow work in a detached background refresher; `stat` before `open`
  (19 k against 128 k instructions); fixed stack buffers.

**So a separate binary in the chain costs at least one more process image
(about 9–12 M instructions, roughly half a millisecond), however little it
does.** The test wrapper used for the chaining check (a shell script) added
1–2.7 ms, almost all of it its own process launches.

### The shape that follows

1. **The user has no statusline:** Pacer's own small binary is the
   statusline. No process is added.
2. **The user's statusline is a native program:** a few lines in it hand the
   raw bytes to Pacer (one non-blocking datagram send: microseconds). No
   process is added.
3. **Anything else:** Pacer's forwarder goes in front. It reads stdin into a
   fixed buffer, sends the raw bytes to the daemon's datagram socket with a
   non-blocking send (dropped if the daemon is absent or busy), puts the same
   bytes on a pipe as the user's stdin, and `execve`s the user's command:
   no fork, no JSON parsing, no allocation, no file write, no network.
   A plain `path args` command is `execve`d directly; one with shell syntax
   goes through `/bin/sh -c`, as it did without Pacer. Input larger than the
   buffer is copied through.

The setting itself survives a missing forwarder, with shell builtins only:
`[ -x <link> ] && exec <link> …; exec <user command>`. The link is a
user-owned stable path into the app (the same pattern as
`CommandLineToolInstaller`'s middle link), so an app removed mid-update or a
broken install falls through to the user's line.

The daemon parses, parse-or-skip. Unknown or missing fields are counted by
name (never by value) and reported once per Claude Code version.

## Open questions

- Measured 2026-12-18: limits from `claude -p` appear only with
  `--output-format stream-json --verbose`; text and json output carry none, and
  no statusline command runs. A minimal run of its own (`--model haiku --tools
  "" --system-prompt "Reply ok." --no-session-persistence`) returned both
  windows for 400 input and 4 output tokens, `total_cost_usd` 0.000042, 0.5 s.
- What `fastWeeklyPace` means, and whether the endpoint rounds or ceils.
- Whether statusline `refreshInterval` or `padding` change render frequency.

## How it was measured

Throwaway `docker run --rm` containers; the token passed by variable **name**
(`-e CLAUDE_CODE_OAUTH_TOKEN` with the value in the calling environment), never
as `-e VAR=value`, which puts it in the process list. Onboarding and the trust
dialog skipped with a minimal `~/.claude.json`; interactive sessions driven
under a pseudo-terminal; an `otel/opentelemetry-collector-contrib` receiver
stamping arrival times; about 40 model calls in all, mostly Haiku.
