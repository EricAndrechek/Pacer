# The Mac app's old store, taken in once

`pacer import mac-store [FILE]` reads the SwiftData file that the Mac app kept until it moved
onto this core, and stores what only that file still knows: requests whose transcripts are
gone, readings of the limits, who was logged in, what git said about folders, and what
somebody set up. The code is `crates/import-mac`; what is Claude's in it is
`crates/source-claude/src/logins/mac.rs`.

A stored fact cannot be taken back. (A setting can: it is said again.) So the rules are
written here first, and one of them stands above the others: **what is not certain is left
out and counted, never guessed.** The old file stays where it is, so a later version can
still take in what this one left. What was stored wrongly stays for good.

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
has finished. None from here ever is, so beside these it is about all of the request: its
numbers count, for all parts of it, only when it has more output than they have together.
Otherwise the parts do, and it adds nothing. So no request is ever counted for more than the
larger of the two. It takes telemetry of work from before the import, of which the transcript
is gone.

A key is read only when it is exactly that: two ids of letters, digits, `_`, `-` and `.`,
one colon between them, and at most one `#` with a plain number at the end. Any other row
counts as one without a key.

**A row without a key** is of a line that lacked one of the two ids. The app kept nothing
else of them, so it cannot be told which line of a transcript it is, and the app stored
every streamed copy of such an answer as a row of its own. So:

- When this store has a request of the same session from a transcript, the row is left out.
  Transcripts are whole files: where one is still there, its lines were read, and the row
  would count an answer twice.
- When something of the transcripts could not be read just now, it waits. Its session may be in
  there, and once it is stored nothing takes it back. So it is left out **for now** and counted
  as that, and the import is not whole: it ends with exit code 3, and `import.isWhole` stays
  false. The next run takes the row in once everything could be read, or leaves it out for good
  because the transcript has it.
- Otherwise it is stored, known as its session, its millisecond, its model and its five
  numbers of tokens. All that are alike in those are one. The check counts the others as
  left out.

This only works after the transcripts were read, so the command reads them first, itself, also
beside a daemon that says it has everything. What counts as not read:

- a file or folder that is there and cannot be opened, or not to its end,
- one that went away while it was looked at: it may only have been moved to where had been
  looked already. The next run sees what became of it,
- a config folder that is closed, or a link to a disk that is not connected, beside another one
  that can be read.

Where there is nothing but such a config folder, or `CLAUDE_CONFIG_DIR` names one that is not
there, the command takes nothing in and says so. **No folder of transcripts at all** is something
else: they were deleted, or only the old store came to this computer. Then it is the only copy,
and everything is taken in.

Claude Desktops that only the app was told of have transcripts too, so their folders are set up
before the transcripts are read.

**Left out as already known:** a row whose request this store has from a transcript as
finished, or with the same output. Importing it would change no total and double the store.
A copy with nothing but zeros knows nothing, also when it says that it is finished. A session
that was forked begins with such copies of older answers, and the app may be the only one
that still has the answer.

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

Left out: a row without a share, a time or a name of the limit. And what was paid beyond the plan
where the app wrote down no limit of the same moment, as there is no reading to keep it with. The
command says how many of each there are.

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

`name` is the organization's name. What somebody typed over it is
[a setting](#what-somebody-set-up), and the app's email address is never taken in. `plan` is the
one known at that moment from `AccountPlanEvent`; before the first of those it is not known and
not said. When a plan changes while its account is logged in, that is one more link.

**What the app has taken back.** It finds out late that a login was another one, and then changes
what it wrote about the time before: the span that was wrong ends as it begins, and the right
account gets one from there. An import from before has stored the wrong one as a link, and a
stored link stays. So the next import looks at each marked link of the login, and where the file
names another account for that moment by now, it writes one more link **a millisecond later**, as
the later word holds: to the account that the file names, or to nobody where it names none. It
says `"mac-store.corrects":true`. Once that is there, nothing is written again.

- Where this Pacer saw a login itself since the file's last word before that moment, that holds and
  is what is written: the wrong link had only hidden it.
- The file speaks of the time from its first span to the last thing in it. An older copy of it
  corrects nothing that came after it.
- A link of a session is not corrected: it counts for all that the session does, and the file
  names no moment from which it would not. The check says when one is wrong.

**Sessions on another login.** The app knew of some sessions that they were not on the
ordinary login: those of Claude Desktop, and of profiles of their own. It kept that as the
account of each request. Such a link counts for all of the session and all it does later, so
it needs proof. A session gets one, from its first request on, when

- all its rows name one account,
- for **every** one of them the links above say another, and
- for at least one of them the login had not changed for **an hour**.

The last is because nothing is certain just after a switch: a session goes on with the login
that it had, and the app learned of the new one some minutes late. In a real file sessions
that did follow the login disagreed with it for up to a quarter of an hour. Each of those
that never agreed with it had a request more than an hour after one.

A session of which only some rows disagree, or whose rows name several accounts, gets none;
the check counts what differs. And no session is ever linked to nobody, but those of Desktop's
agents.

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

This store never writes an account into a request. The tokens and keys of logins, and which
login asked, are not taken in.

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

1. It sets up the folders of Claude Desktops, and reads what is new in the transcripts.
2. Folders, then logins, then readings, then requests: in that order each request finds its
   project and its account when it is stored.
3. It looks at the folders that only these requests name, right away and also beside a
   daemon. Until then their projects go by their paths, and what somebody joined cannot be
   found.
4. It sets up what somebody had set up in the app.
5. It holds the result against the old file.

Each batch is stored together with how far it came, for that file (by the id Core Data gave
it). Killed at any point, the next run goes on there, a millisecond before the last moment
that it stored: the app's times are finer than that. One that was finished begins from the
beginning: the app may have written since, and everything is stored once however often it
comes. So running it again heals whatever is missing. The command says that too, where it
ends with exit code 3.

## The check

It reads the old file once more, by itself, and compares with what this store answers. What
counts is added up a second way, which shares nothing with the code that made the facts: by
SQL over the file's own columns, against the totals that every command shows.

1. **Requests**, each one: its time, its model and its tokens. It is one of these, and how
   many are which is told:
   - the same here,
   - known from a transcript, or finished by telemetry, which says the same and only another
     time: an answer has one for each of its lines, and the app did not always keep the one
     that this core does. A transcript can also know of thinking where the app did not yet,
   - known from one of them with another model or other tokens, which then count,
   - left out by a rule above, or left for a later run,
   - **missing**, or imported and **not the same**.

   Those that only this store has are newer, or the app never read them, or are from another
   old file.

   Then what counts for each request, after all that other copies say of it: never less than
   the app had, and never more than anybody says. And for each UTC day, model and account
   the sum of each kind of token, which has to come out even.
2. **Readings**: for each account, limit and source, every minute of the old file is here,
   with the same share, or with a later one of the same minute.
3. **Links and folders**: every one that the old file gives is here, and no imported link of the
   login names another account than the file does, unless it is corrected. And each session that
   was linked is looked up once more in the file's two tables: a link is **wrong** when a
   request of it was made while that account was logged in, or when none was made an hour
   after a switch.
4. **Settings**: each one that the app has holds here, or somebody said otherwise. So does the
   token of its API: one that never came is missing, and one that was removed here is not.
5. **Cost**, for each local day and model where the tokens are the same: against the app's
   own totals, to a hundredth of a cent.
6. **Accounts**: how many requests have another one here than in the app.
7. **Projects**: how the app's projects map to the projects here.

**It fails** when a request, a reading, a link, a folder or a setting that should be here is
not, when an imported one says something else, when a sum does not come out even, or when rows
wait for a later run. Then the command ends with exit code 3. The last three points are told and fail nothing: cost,
accounts and projects are worked out from the facts, with newer prices or better rules at
any time, and the old file was not always right about them.

## Versions of the old file

The tables and columns read here are the same in every version from 0.9.0 to 0.9.23. An
older file can lack some. A missing column is "not known", and a missing table has nothing in
it; both are told. Without `TokenSample`, or without its time, session, model or tokens,
the file is refused, and nothing is stored.

## What somebody set up

As the settings of [settings.md](settings.md), each stored with the mark.

**What was said here counts before what the app has**, whenever it was said, also that a
setting is taken back, and for a project under any of its names. So an import never writes
over anybody's word. Only what an earlier import wrote, and nobody changed here, is written
anew when the app has something else by now: until it is gone somebody may still use it.
What somebody removed in the app since then stays here, as nothing tells a removed setting
from one that the file never had.

`at` is when the app says that it was set, or 1970 where it did not keep that. So any other
word about it, also one from another machine, counts before it. For two projects it is always
1970, as the latest word about any pair is heard first. What holds without being said is not
said.

| The app's | Here |
| --- | --- |
| `ProjectPathAlias`, by hand and found by the app | `project.pair`, see below |
| `ProjectMeta.colorHex`, which somebody picked | `project.color`, the `hex` in it |
| `ProjectMeta.colorSeed`, or the name that the app has for the project where that is empty | the `seed` in `project.color`: what the app made its own colour of, so that the project keeps that too. Only a number comes over, as the text can have a folder in it: 64-bit FNV-1a of its UTF-8 and then the last step of MurmurHash3, as `pacerFNV1a` in the app has it, in 16 hexadecimal digits. Of several projects of the app that are one here it is that of the one with most requests |
| `ProjectBudget` | `project.budget` |
| `ProjectCollection` | `collection`, with its id, its order, and its projects by their names here; its rules are `collection.folders`, with `~` written out |
| `AlertRule` for a limit, one row for each percentage | `alert.limit`, all of them in one. Where each was switched off: all of them, with `on` false |
| the other rows of `AlertRule` | `alert.rule` with its id |
| thresholds of the 5 hours and the 7 days | `alert.limit` |
| the day's cost, the day's summary, a reset, an early reset | `alert.day_cost`, `alert.day_summary`, `alert.reset`, `alert.early_reset` |
| `Account.displayName`, where somebody typed it | `account.name`, see below |
| the local API, where it was on | `api.port`, and its token, see below |
| folders of Claude Desktop, that somebody added or the app saw in use | `desktop.folders`, with `~` written out, and not those that are found anyway |
| that Claude Desktop's logins are read (`pacer.desktop.credentialsEnabled`), where it was on | `online.desktop` |

The thresholds, the days, the local API, Desktop's folders and its logins are from the app's
preferences, a property list beside the store. Logins are in there too, so only these values are looked at. A
store that was copied somewhere else has none beside it, which is told.

**What is left out is told by name**: in the command's answer how many of each, and for the app
that has it done as a list in [`/v1/store`](api.md#v1store), `import.left`. To it belongs also what
the app could say and no Pacer does now, only where somebody had it on: warnings that a limit will
be full before it resets, alerts by estimates, and alerts that are muted at that moment.

**Claude Desktop's folders.** The app was told of some, and remembered others that it had seen
running with `--user-data-dir`. Both are taken, also where they are not there now. One could run
with a `CLAUDE_CONFIG_DIR` of its own, where its Code tab keeps its transcripts; those are not read
here, and that is told.

**Claude Desktop's logins.** Where the app read them, the daemon does. Before it asks the
keychain for Desktop's key, it opens them with the copy of the key that the app kept, where the
keychain gives that without asking anybody, so the move brings up no dialog while Desktop's key
is the same. It asks only when that copy cannot be read or opens nothing, and it has no token of
Desktop's that still works ([online](online.md#claude-desktop)). The copy is not taken into
anything. A token that somebody gave the app by hand
(`pacer.oauth.tokenOverride`) is not taken: `pacer tokens add` takes it where it is still wanted.

**The tokens that the app kept** are in its own items of the keychain, not in its store or its
preferences, and the import does not take them. The daemon reads them once, before it keeps any
itself, only where the keychain gives them without asking anybody
([online](online.md#the-tokens-pacer-keeps)).

**Names of accounts.** The app had one name for each account, whoever gave it, and the time of
none. Only what somebody typed is taken:

- Not what the app made up itself: `Claude account (…)`, `Account ` and the last four letters of
  the id, `Primary account`.
- Not what an account switcher calls it. Where nobody had typed a name the app took the one that
  `cswap alias` gave, and the store does not say which of the two it is. claude-swap's own list
  does, where it is still there: the same name for the same account is left out and counted, also
  when somebody typed it in both places.

The email address and the organization's name were never in that field.

**The local API** is taken over as it was, only where it was switched on: `address` and `port` go
into the setting, and the token into the file `api-token`, as `pacer config token set` puts it
there. Who could reach it and whether they needed a token was somebody's choice, so also an API for
a whole network stays one, and one without a token is one without. (At `0.0.0.0` the app also
answered IPv6, and this core does not.)

- **It is taken as a whole.** Where the address cannot be one here (`http://…`, one with a port),
  or the token cannot be sent in a header, there is no port either, and the command says so. The
  token is written before the port is set, as a daemon opens that at once.
- **The token comes with the port, once.** A file does not say who wrote it, nor that there was
  one. So one that is there stays. And where `api.port` was set before, by somebody or by an
  earlier import, a token that is not there stays away: somebody removed it, or wanted none. The
  command says when the app has one and the port is open here without.
- The token is in no answer, no log and no error.
- As long as the app has the port, the daemon waits for it ([`api.port`](settings.md#the-local-api)).

**Projects.** The app named a project after a folder and could count the work of any folder
for it. Here a repository's address is the project, or else the folder, and most of what the
app had joined is one by that. For the rest, after all folders were looked at: where one
project of the app's is several here, each part becomes part of what the app's folder is
today. That covers folders that somebody joined by hand, ones that were gone before anybody
looked, and a place that had another repository before.

- **Two of the app's projects never become one by this.** Where a part is in another one of
  them too, that stays as it is, and is counted: a request can only be moved with all of its
  project.
- **Two that somebody took apart** stay apart where they have two names here. Two copies of
  one repository have one, and are one project: that cannot be said here, and is counted.

**`alerts.on` is not touched**, whatever the app has. Until the app is gone it says its alerts
itself, and somebody would hear everything twice. Whoever replaces the app switches it on
where `pacer.notifications.enabled` is true.

Not taken in, as nothing here has a place for it: an alert for a limit of one account (it
would be one for all accounts), warnings about the pace, whether alerts go by readings or
estimates, and what was muted, which is over with the limit's next reset. All of them are told by
name, see above. Neither is how the app looks: its menu bar and its windows. What the app worked out (totals, forecasts,
prices) is worked out anew.

## What is least certain

1. **Rows without a key** where the transcript is gone. The app counted streamed copies of
   one answer separately, and so do these rows. And should their transcript turn up after the
   import, from a backup or another disk, what they say is counted twice: nothing in them
   tells which of its lines they were. The same holds for transcripts in a folder that only
   another `CLAUDE_CONFIG_DIR` names than the command was started with.
2. **A session's link holds from then on.** If such a session is gone on with later on
   another login, its new work counts for the old account until an answer names another. That
   it was Claude Desktop's is only concluded, from there being no profile with that login.
   The hour is measured on one real file.
3. **A session with a transcript loses its rows without a key**, also when the transcript of
   one of its subagents was deleted and only that had them.
4. **A name that an account switcher gave once** and has changed since, or whose list is gone,
   counts as typed in the app. It is a setting, and can be said again.
