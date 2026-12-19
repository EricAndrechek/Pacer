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

**What is not understood is said**, in the words and the places for lines of transcripts: the notes
of `pacer usage`, `pacer doctor`, the API and what the makers hear. A number with `tokens` in its name
that this version does not know, one that it knows and that is missing or no whole number, and a
request without its id. But a request of somebody's work without its id (`query_source` is `sdk`,
`repl_main_thread` or `agent:…`) is passed over, as the transcript has it and tells for itself.
A message is gone once it was read, so the daemon keeps this in the store as the gaps of one thing for
each quarter of an hour in which some came, named by when the first did. No later version can make it
good, so it stays (`deleted` in the API).

## The door

`telemetry.json` in Pacer's data folder has a port and a random token, and only its owner can read
it (`pacer_daemon::Intake`). The daemon looks at it every ten seconds: it listens at that port of
this computer while the file says so, and stops when the file is gone or says another. While it
listens, `/` in the API has `telemetry` (see `api.md`).

One way in: `POST /v1/logs`, JSON, not compressed, with a `Content-Length`.

| Status | When |
| --- | --- |
| 200 `{}` | Taken. Also what another program sent, or an event of no use: a complaint would show there. |
| 200 `{}`, counted as `dropped` | Too much: 32 messages or 16 MiB are being read, or 4096 facts wait to be stored. |
| 401, 403 | Without the token; from a web page. Nothing of it was read. |
| 400, 404, 405, 411, 413, 415 | No OTLP in JSON; elsewhere; not a `POST`; without a length; over 4 MiB; another form. |

Any program on this computer can open connections here and say nothing. Each has 2 seconds for its
headers, and where 32 are open the one that waits longest without the token shown makes room for the
next. Either is told 408. So they never keep out one with the token.

**Nobody waits for it.** `claude -p` waits up to two seconds at its end for a receiver that hangs.
So each is answered at once whatever the state of the rest, also where that means to throw it away:
what is lost is the latency of an answer, or a small request of Claude Code's own. `pacer doctor`
says how many.

## What setup does

`crates/pacer/src/setup/requests.rs` decides, `pacer_source_claude::settings` writes nine variables
into `env` in `settings.json`. They turn on the exporter for logs and no other, by the variables that
are for logs alone, with 250 ms as the longest wait.

- Only together with the background service. Without one nobody listens, and what is there of it
  is taken out. Where systemd could not start it, they stay: setup is to try again, and doctor says
  that nobody listens.
- Not where anything of `OTEL_*` or `CLAUDE_CODE_ENABLE_TELEMETRY` is in an organization's settings,
  in the person's own or in their shell. Somebody set telemetry up, or turned it off, and adding to it
  could send the event log, and Pacer's token with it, to a collector that only asked for metrics. One
  line says that it is left alone. An organization's goes before what Pacer wrote earlier, which is
  then taken out.
- Setup sees only the shell that it runs in, and Claude Code's settings go before any shell. So where
  somebody turns telemetry on for one folder, with direnv perhaps, theirs would get nothing. There
  `pacer doctor` says so, and setup takes Pacer's out.
- Not into a `settings.json` that is a link. It leads to dotfiles that several computers share, or
  everybody, and the token is for one. `--background-requests` does it all the same.
- Not for a Claude Code that is too old for the plugin. Those before 2.1.200 do not say which request
  they speak of.
- `--no-background-requests` takes it out and is remembered. `--remove` takes it out to the byte.
- **The file has a token in it from then on, so others may not read it any more** (it is 644 where
  Claude Code made it). Its mode comes back when the token goes, unless somebody changed it since.
- What a person changes in these variables stays as they have it.
- A session that runs already goes on without it.

## Two people on one computer

Each has a port and a token of their own. Setup takes the first free port from 7224 on, beginning at
another one for each user, and keeps it.

The token opens this door for posting and nothing else: no answer ever says what is stored, and the
API has tokens of its own.

**While the daemon does not run, the port is free for anybody on this computer.** Whoever listens there
then is sent the events of sessions that go on: which models were asked and when, the tokens and the
ids of sessions and requests, an email address and the id of the account with a full login (so the
documentation says), prompts and commands if the person turned those on, and the token. With that they
can tell Pacer of requests that never were, until setup makes another. They cannot read anything of
Pacer's. The service restarts the daemon within five seconds, so this takes somebody who waits for it.
`pacer doctor` says when another program has the port, and setup then takes another port and another
token.
