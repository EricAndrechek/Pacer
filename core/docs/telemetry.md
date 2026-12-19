# What Claude Code says by OpenTelemetry

Claude Code can send an event for each of its requests to an address it is given. The daemon
takes them (`crates/daemon/src/intake.rs`), `pacer-source-claude` reads them (`telemetry`), and
they are facts like those from transcripts, with `"source":"telemetry"`. What was measured is in
`docs/research/claude-code-data-sources.md`.

**What it adds**

- Requests that are in no transcript: a session's title, the summary at `/compact`, suggestions,
  pages fetched, the check of the quota, and all of a session that keeps no transcript.
- How long each answer took, and how long until its first piece (`claude-code.duration_ms`,
  `claude-code.ttft_ms`).
- How long the answer was that somebody interrupted, as Claude Code estimates it. The transcript
  has the number from when it began.

It says nothing of limits, of the account or of the folder. So the project of a request that no
transcript has is not known, and such a request decides neither the project of its session nor
the models it works with. Without a daemon, or without any of this, there is only less to know:
the transcripts count, and what both have counts once (`record-format.md`, "Copies of one request
from two sources").

**What is never kept.** The same messages hold prompts, answers, commands and names of files if
somebody turned that on for a collector of their own. Two kinds of events are read, and of these
only numbers and the texts in one list of names (`telemetry/wire.rs`). All else is passed over
while the message is read. An error says its status and not its words.

## The door

`telemetry.json` in Pacer's data folder has a port and a random token, and only its owner can
read it. `pacer_daemon::Intake::make(folder, token)` writes it once: the first free port from
7224 on. The daemon looks for it every ten seconds until it is there, so it need not be started
again. Then it listens at that port of this computer, and `/` in the API has `telemetry` (see
`api.md`).

One way in: `POST /v1/logs`, JSON, not compressed, with a `Content-Length`.

| Status | When |
| --- | --- |
| 200 `{}` | Taken. Also what another program sent, or an event of no use: a complaint would show there. |
| 401, 403 | Without the token; from a web page. Nothing of it was read. |
| 400, 404, 405, 411, 413, 415 | No OTLP in JSON; elsewhere; not a `POST`; without a length; over 4 MiB; another form. |
| 503 | 32 connections are open, 16 MiB are being read, or 4096 facts wait to be stored. |

## What setup has to do

1. **Ask whether it may.** Not where `pacer_source_claude::telemetry_already_set` finds
   something among the names of the variables in the managed settings (`env`), in the person's own
   `settings.json` and in their shell: somebody set telemetry up or turned it off. Adding to it
   could send the event log, and Pacer's token with it, to a collector that only asked for
   metrics. What Pacer itself wrote before is no reason.
2. `Intake::make` with 32 random bytes as text. An existing one is returned as it is, so
   setting up again changes nothing.
3. Add what `pacer_source_claude::telemetry_settings(port, token)` returns, nine variables, to
   `env` in `settings.json`. **The file holds the token from then on: give it the mode 600 if
   others can read it.** (The folder `~/.claude` is 755 where Claude Code made it.)
4. Sessions that run already go on without it.

To undo it: take the nine out, delete `telemetry.json`, and start the daemon again, as an open
door stays open until then.

Only with a daemon that a service keeps running. Where nobody listens nothing is lost and nothing
is slower, but the port is free for another user of the computer, who would then be sent these
events, with the texts in them if the person turned those on, and the token. With that they could
tell Pacer of requests that never were, and nothing else.
