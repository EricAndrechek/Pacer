# The Mac app's old store, taken in once

`pacer import mac-store [FILE]` reads the SwiftData file that the Mac app kept until it moved
onto this core, and stores what only that file still knows: requests whose transcripts are
gone, readings of the limits, who was logged in, and what git said about folders. The code is
`crates/import-mac`; what is Claude's in it is `crates/source-claude/src/logins/mac.rs`.

A stored fact cannot be taken back. So the rules are written here first, and one of them
stands above the others: **what is not certain is left out and counted, never guessed.** The
old file stays where it is, so a later version can still take in what this one left. What was
stored wrongly stays for good.

## What every imported fact has in common

- **The file is only read**, in one transaction, so that what the app may still write in the
  meantime is not half seen. It is a Core Data file: a table `Z<ENTITY>` with columns
  `Z<NAME>`, and times in seconds since 2001, whole or not. They are rounded to the
  millisecond the app had read.
- **`writer` is this store's own id.** The file has to be this Mac's: its folders and its
  login are taken for those of this machine. Nothing in the file could show that it is not.
- **The mark.** A request has the source `mac-store` and `reader` 1. Readings, links and
  folders have no such fields, or have the name of who was asked, which must stay true; they
  say `"mac-store.reader":1` beside their own. A rule that changes what is made of a row
  raises the number.
- Every batch waits for the disk (`only_copy`), and has the checkpoint of where it stopped.

## Requests

One row of `TokenSample` is one request, unless it is left out:

| Field | From |
| --- | --- |
| `request`, `message`, `part` | `dedupKey`, see below |
| `at`, `session`, `model`, `client` | as they are |
| `folder` | `originalProjectPath`, the folder as the transcript had it. Not `projectPath`, which the app had worked out. Rows from before it kept both have the worked-out one in both, and nothing tells them apart |
| tokens | all five kinds, zero included: the app wrote a kind that was missing as zero, so which of the zeros were said is not known |
| `thinking`, `speed`, `region` | as they are, absent where the app had none |
| `cost` | `sourceCostUSD`, what Claude Code itself said it cost. Never what the app worked out |
| `done` | always false: the app did not keep it |

**`done` false** means here "nobody knows", and it is the careful side: a transcript's
finished copy always counts before this one, and this one only adds to an unfinished one when
it has more output. A request that nothing else knows counts the same either way.

**The message id.** `dedupKey` is `message:request`, with `#n` for every model call but the
last of an answer that took several. The app took both ids from one line of the transcript,
so they mean what they mean in a transcript, and the rule in
[record-format.md](record-format.md) is worded by that: only a transcript, or a store that
was filled from one, sets the message. Without it two messages of one request, which real
histories have, would be one record. `n` counts as `part` does: from 0, calls that Claude
Code made up (`<synthetic>`) included though none of those is stored. The app's own
tests and this crate's read the same answers for that (`testdata/mac-store/keys.json`).

Telemetry knows no message. Of two messages of one request it belongs to the one a transcript
has finished. When neither has one, `settle` gives it to the first, and its tokens are then
counted for that one. It takes telemetry of work from before the import, of which the
transcript is gone.

A key is read only when it is exactly that: two ids of letters, digits, `_`, `-` and `.`,
one colon between them, and at most one `#` with a plain number at the end. Any other row
counts as one without a key.

**A row without a key** is of a line that lacked one of the two ids. The app kept nothing
else of them, so it cannot be told which line of a transcript it is, and the app stored
every streamed copy of such an answer as a row of its own. So:

- When this store has a request of the same session from a transcript, the row is left out.
  Transcripts are whole files: where one is still there, its lines were read, and the row
  would count an answer twice.
- Otherwise it is stored, known as its session, its millisecond, its model and its five
  numbers of tokens. All that are alike in those are one. The check counts the others as
  left out.

This only works after the transcripts were read, so the command reads them first and takes
nothing in when it could not.

**Left out as already known:** a row whose request this store has from a transcript as
finished, or with the same output. Importing it would change no total and double the store.

**Left out for good:** a row of the model `<synthetic>`, and one that breaks a rule every
fact has to keep (a negative number, a time before 1970).

## Readings of limits

`RateLimitSample`, `UsageLimitSample` and `AccountUsageArchive`, which has the rows of both
that the app had moved out of the way. They become what this core's own question to the same
server becomes (`crates/source-claude/src/logins/answer.rs`), by the same code:

- `source` is who was asked: `oauth` is `usage-endpoint`, `cswap` and `switcher` are
  `claude-swap`. With any other name the series would begin anew on the day of the import.
- `account` is `anthropic/<organization>`. A row without one, or with the app's word for
  "not known", gets none: the login links below say whose it was.
- `is_active` and a `severity` that is not `normal` go into the extras, as they do live. So
  does what was paid beyond the plan, with the first reading of that minute
  (`mac-store.extra_usage_cents`).
- **One reading a minute** of each limit from each source is kept, the latest, as the record
  format says. The app often wrote the same limit of one answer to two tables. Those are one
  reading with the extras of both, and are put together before they are stored, because the
  store would keep one of the two.

Left out: a row without a share, a time or a name of the limit.

## Who was logged in

`AccountActivation` has spans of time, each with an account. Those of the ordinary login
(no `rootPath`) that are longer than nothing become links of this machine's login. A span of
no length was found wrong by the app and is left out.

At each moment where a span begins or ends, the account is that of the span around it that
began last, as the app looked it up. A link is written where that differs from before:
**also one without an account, where a span ends and no other is around it.** A time before
1970, the app's "since ever", is 1970.

| The app's `source` | `evidence` |
| --- | --- |
| `observed`, `credential`, `external` | `login_file` |
| `manual` | `person` |
| `backfill`, and any other | `imported` |

`imported` is a new word and the weakest: the app had worked it out, and nobody saw it. The
app's own word is kept beside it (`mac-store.source`).

`name` is the organization's name. What somebody typed over it is a setting and is not taken
in here, and the app's email address is never taken in. `plan` is the one known at that
moment from `AccountPlanEvent`; before the first of those it is not known and not said. When
a plan changes while its account is logged in, that is one more link.

**Sessions on another login.** The app knew of some sessions that they were not on the
ordinary login: those of Claude Desktop, and of profiles of their own. It kept that as the
account of each request. When all rows of a session name one account and the links above say
another for any of them, the session gets a link of its own from its first request on. A
session whose rows name several accounts gets none; the check counts what differs.

A session of Claude Desktop's agents gets one also where the account is the same, and one
without an account when the app knew none: Desktop signs in by itself. The app counted them
all as one project by a name that is no path, and by that they are known. Their folder is
stored as it was, and the one project follows from it by the rule of `pacer-domain`.

The evidence is what the app had gone by, as far as that can be told:

- `session_record` for the agents, and for a session on an account that no span with a
  `rootPath` has: the app knew of no profile with that login, so it had it from the record
  that Claude Desktop keeps. Such a session does not follow Claude Code's login when that
  changes.
- `imported` for the others. Both ways are possible there, or the file cannot say.

A session of Desktop's Code tab on the same account as Claude Code gets no link. Nothing in
the file shows that it was Desktop's, and its work is counted right without. When it is gone
on with, its transcript tells.

This store never writes an account into a request. Tokens, keys and which login asked are
not taken in.

## Folders

A row of `ProjectPathProbe` is stored only when git really said something there: it names the
top of a repository and an address that can be read. Then the folder was there, in that
repository, when it was looked at. Left out:

- Rows without a repository. The app did not write down whether the folder was gone or only
  in no repository.
- Rows without an address. The app did not write down whether a folder was a worktree, and
  without an address that would make a project of each.
- Places that the system clears by itself. This core's own look says that of them.

So `main` in these is the same as `top`, which is wrong in a worktree. The address decides
the project in both cases. Addresses go through `RemoteAddress`, as older versions of the app
kept them with whatever password was in them.

## What a run does

1. It reads what is new in the transcripts, as every command does.
2. Folders, then logins, then readings, then requests: in that order each request finds its
   project and its account when it is stored.
3. It looks at the folders that only these requests name, as at any others.
4. It holds the result against the old file.

Each batch is stored together with how far it came, for that file (by the id Core Data gave
it). Killed at any point, the next run goes on there. One that was finished begins from the
beginning: the app may have written since, and everything is stored once however often it
comes.

## The check

It reads the old file once more, by itself, and compares with what this store answers.

1. **Requests**, each one: its time, its model and its tokens. It is one of these, and how
   many are which is told:
   - the same here,
   - known from a transcript, or finished by telemetry, which says the same and only another
     time: an answer has one for each of its lines, and the app did not always keep the one
     that this core does. A transcript can also know of thinking where the app did not yet,
   - known from one of them with another model or other tokens, which then count,
   - left out by a rule above,
   - **missing**, or imported and **not the same**.

   Those that only this store has are newer, or the app never read them, or are from another
   old file. And for each UTC day and model the number of requests and the sum of each kind of
   token are those that the store and the file give by themselves, so that none was passed
   over.
2. **Readings**: for each account, limit and source, every minute of the old file is here,
   with the same share, or with a later one of the same minute.
3. **Links and folders**: every one that the old file gives is here.
4. **Cost**, for each local day and model where the tokens are the same: against the app's
   own totals, to a hundredth of a cent.
5. **Accounts**: how many requests have another one here than in the app.
6. **Projects**: how the app's projects map to the projects here.

**It fails** when a request, a reading, a link or a folder that should be here is not, when an
imported one says something else, or when a sum does not come out even. Then the command ends
with exit code 3. The last three points are told and fail nothing: cost, accounts and
projects are worked out from the facts, with newer prices or better rules at any time, and
the old file was not always right about them.

## Versions of the old file

The tables and columns read here are the same in every version from 0.9.0 to 0.9.23. An
older file can lack some. A missing column is "not known", and a missing table has nothing in
it; both are told. Without `TokenSample`, or without its time, session, model or tokens,
the file is refused, and nothing is stored.

## Not taken in

Settings, alerts, budgets, collections, and the projects somebody merged: another package,
which finds the old file open and the map of projects ready (`crates/import-mac/src/lib.rs`).
What the app worked out (totals, forecasts, prices) is worked out anew.

## What is least certain

1. **Rows without a key** where the transcript is gone. The app counted streamed copies of
   one answer separately, and so do these rows.
2. **A session's link holds from then on.** If such a session is gone on with later on
   another login, its new work counts for the old account until an answer names another. That
   it was Claude Desktop's is only concluded, from there being no profile with that login.
3. **A session with a transcript loses its rows without a key**, also when the transcript of
   one of its subagents was deleted and only that had them.
