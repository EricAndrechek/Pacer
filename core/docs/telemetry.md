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

`telemetry.json` in Pacer's data folder has a port, and `pacer-headers.json` beside it a random token,
as the header that Claude Code is to send: `{"x-pacer-token":"pacer-…"}`. Only their owner can read
them (`pacer_daemon::Intake`), and the token is in no other file. The daemon looks at them every ten
seconds: it listens at that port of this computer while they say so, and stops when they are gone or say
another. While it listens, `/` in the API has `telemetry` (see `api.md`).

The header is one of Pacer's own and not `Authorization`, as Claude Code sends the same headers with all
its signals: a person's own metrics, which go to a collector of theirs, would lose the one they need.
`Authorization` opens nothing here.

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

`crates/pacer/src/setup/requests.rs` decides, `pacer_source_claude::settings` writes eight variables
into `env` in `settings.json`. They turn on the exporter for logs and no other, by the variables that
are for logs alone, with 250 ms as the longest wait. Beside `env` goes the command that gives the header:

```json
"otelHeadersHelper": "cat '…/pacer-headers.json' 2>/dev/null || echo '{}'"
```

**So there is no token in the settings**, which many people keep in a repository, some of them with a
program that commits every change. Claude Code has `/bin/sh` run the command at its start and every 29
minutes. From start to end `claude -p` took 94 ms with the token in a variable, 97 ms with a `cat` of
the file and 100 ms with this command where there is no file: then no header is sent and nothing is
printed, while a command that fails has Claude Code write a line each time (2.1.353).

- Only together with the background service. Without one nobody listens, and what is there of it
  is taken out. Where systemd could not start it, they stay: setup is to try again, and doctor says
  that nobody listens.
- In the Mac app, which has a service of its own that setup does not see, only with
  `--background-requests`: the app says it for whoever has it count in the background. What is there
  already is kept right without it.
- Not where anything of `OTEL_*` or `CLAUDE_CODE_ENABLE_TELEMETRY` is in an organization's settings,
  in the person's own or in their shell, nor another `otelHeadersHelper` in the first two: there is only
  one for everything. Somebody set telemetry up, or turned it off, and adding to it could send the event
  log, and Pacer's token with it, to a collector that only asked for metrics. One line says that it is
  left alone. What Pacer wrote earlier is then taken out.
- What a session of Claude Code's passes on to the programs that it starts is nobody's word. That is
  `CLAUDE_CODE_ENABLE_TELEMETRY` and nothing of `OTEL_*`, and it can be Pacer's own from before its
  lines were taken out: setup would do nothing then, in the app too, until the last such session is
  over. So where `CLAUDECODE` is there as well, a 1 alone does not count. But it can also be the
  person's, from the shell that they started Claude Code in, and that must not go quiet. So the files
  that set up their shells are looked through for it and for `OTEL_*`, and what is in one of them counts.
  What only a program like direnv sets is not seen from inside a session, and is from the shell itself.
- What is Pacer's is known by what it says: the command by the name of the file, and the variables by
  the command, or by being all as Pacer writes them where another command took its place.
- Setup sees only the shell that it runs in, and Claude Code's settings go before any shell. So where
  somebody turns telemetry on for one folder, with direnv perhaps, theirs would get nothing. There
  `pacer doctor` says so, and setup takes Pacer's out.
- Into a `settings.json` that is a link, too, or that a program copies to other computers. Where there is
  no Pacer, nobody listens and the command gives nothing, which costs nothing. The port and the folder
  are those of one computer, as the plugin's folder is: of two that share one file and both have a
  Pacer, the one where setup ran last is right.
- Into a file that only the person can change, setup shows this with the rest. Not where the file cannot
  be read as settings, as something else could be set up in it.
- Not for a Claude Code that is too old for the plugin. Those before 2.1.200 do not say which request
  they speak of.
- `--no-background-requests` takes it out and is remembered. `--remove` takes it out to the byte.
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
Pacer's. The service restarts the daemon within five seconds (a Mac's within ten), so this takes somebody
who waits for it. On a computer that has the same settings and no Pacer it takes no waiting, and what is
sent there has no token.
`pacer doctor` says when another program has the port, and setup then takes another port and another
token.
