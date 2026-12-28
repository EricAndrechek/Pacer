# The widgets' file

What the widgets of the Mac app are drawn from. macOS starts a program for a moment to draw them,
and that one may open nothing but the files of the app: no socket, no store. So the daemon writes
all that they draw into one file, when it is told where:

```sh
pacer daemon --widget-file "<the app's group container>/widgets.json"
```

`~/` at its start is the home folder, as the app's service is the same file for everybody and
launchd, which reads it, has no word for that.

Without the option there is no file, as on every computer without the app. `pacer_api::Widgets` has
the types and `crates/daemon/src/answers/widgets.rs` what goes into them.
`crates/pacer/tests/screens/widgets.json` is a whole one, of the invented history that the app's own
code answered from, for the tests of whoever reads it.

## When

- **It is written when a widget would show something else, and not before.** macOS draws a widget
  some dozens of times a day and no more, and every time the file is written the app has widgets
  drawn again. So the daemon works it out when it has news (at most every 15 s, as the app has no
  widget drawn again any sooner) and compares what the widgets show of it with what they show of
  the file it wrote last (`pacer_api::Widgets::shows_other_than`):

  | In the file | Told apart by |
  | --- | --- |
  | `usedPercent`, `livePercentage`, also of `points[]` | the whole percent |
  | `costUSD`, and each model's and project's part | the cent |
  | `totalTokens` | three digits (15.3 million) |
  | `resetsAt`, `firstActiveAt`, `lastActiveAt` | the minute |
  | `points[].at` | the 120th of the window that it is in, counted from `resetsAt` to the minute less `lengthSeconds` |
  | `sampledAt` | not at all: no widget shows when a limit was read |
  | `liveUntil` | see below |
  | everything else (names, ids, which windows and days there are, `isActive`, `liveIsEstimate`, `afterGap`) | any change |

  What is written is always the numbers as they are, never the rounded ones. Between two writes
  the file is behind by less than a widget shows: half a percent, half a cent, a minute. A sum
  that a widget adds up from it can be a cent off what the app says until the next one.
- **`liveUntil` moves with every reading**, and no widget shows it: it is when a widget stops
  showing the estimate if nothing new comes. A later one is written once the one in the file is
  two minutes from passing, so that no widget drops an estimate that still stands, and an earlier
  one at once. Whoever keeps a timeline with an entry at `liveUntil` builds it again when the file
  is written.
- Where nothing shows differently the daemon still looks whether its file is there, and puts back
  the one it wrote last if somebody took it away.
- It is a new file each time, which takes the place of the old one in one step. Whoever reads has
  a whole one, and opens it again for the next. After a power cut it can be empty until the daemon
  runs again: what cannot be read is as good as no file.
- It is for its owner alone (mode 600). The folder has to be there. If the file cannot be written,
  the daemon says so in its log, once, and tries again with the next change.
- **The topic `widgets` of [`/v1/changes`](api.md#v1changessincerevision)** says that it was written.
  No program but the app can have widgets drawn again. Whoever connects hears it in the first event,
  as the file may have changed while nobody listened.

## What

As in the [API](api.md): fields have the names they have there, moments are in UTC and whole seconds,
days are those of this computer's time zone, money is in dollars, and a field that is not there
means "not known". Skip fields you do not know.

**There are only days and moments in it, and no "today".** A widget is drawn at midnight and after a
reset too, when nobody has written anything. Nothing was used today when no day has today's date. A
window whose `resetsAt` has passed is empty, and has not begun again as far as anyone knows.

Laid out to be read; the file is one line:

```json
{ "version": 1,
  "activeAccountId": "0a1b2c3d-0000-4000-8000-000000000000",
  "accounts": [
    { "id": "0a1b2c3d-0000-4000-8000-000000000000", "label": "Acme",
      "windows": [
        { "identity": "session", "label": "Session", "group": "session", "lengthSeconds": 18000,
          "usedPercent": 37, "resetsAt": "2026-12-18T17:00:00Z", "sampledAt": "2026-12-18T15:03:40Z",
          "points": [
            { "at": "2026-12-18T12:02:10Z", "usedPercent": 2 },
            { "at": "2026-12-18T12:04:31Z", "usedPercent": 3 },
            { "at": "2026-12-18T15:03:40Z", "usedPercent": 37, "afterGap": true } ] } ],
      "session": { "project": "site", "model": "claude-opus-5", "costUSD": 4.201883,
        "totalTokens": 5120334, "firstActiveAt": "2026-12-18T12:01:58Z",
        "lastActiveAt": "2026-12-18T15:03:37Z" },
      "days": [
        { "date": "2026-12-18", "costUSD": 12.5, "totalTokens": 15310022,
          "models": { "claude-opus-5": 12.25, "claude-haiku-5": 0.25 },
          "projects": { "4171f739e27c": 9.5, "0b7e19c2d3aa": 3 } } ] } ],
  "projects": [
    { "id": "0b7e19c2d3aa", "name": "api" },
    { "id": "4171f739e27c", "name": "site" } ] }
```

| Field | |
| --- | --- |
| `version` | Goes up with a change that a reader of the old one would get wrong. A new field is none. |
| `activeAccountId` | Whose limits to show: who is logged in, as in `/v1/accounts`, or while nobody knows that, the account that most sessions of the last hour were of. Absent when they do not say it either; the limits to show are those of `unattributed` then. |
| `accounts[]` | The active one first, then by id. The last one is `unattributed`, for what no account is known for, and not there without any. **All accounts together are the sum of these**, and their last session is the one with the latest `lastActiveAt`. |
| `id`, `label` | As in `/v1/accounts`. |
| `windows[]` with `identity`, `label`, `group`, `usedPercent`, `resetsAt`, `sampledAt` | As in `/v1/snapshot`, the two that every plan knows first. No `resetsAt` for one that has not begun. `sampledAt` is of the reading that the file was last written for: a later one that says the same is not written ("When"). |
| `windows[].scoped` | There, and true, for one that is in `scoped` of `/v1/snapshot`: of one model, or of another part of what an account is used for. |
| `windows[].isActive` | As in `/v1/snapshot`: whether this is the one of all of them that holds the account back. Absent when nobody said it. |
| `windows[].lengthSeconds` | So one began that long before `resetsAt`. |
| `windows[].livePercentage`, `liveIsEstimate`, `liveUntil` | As in `/v1/limits`: the number to show between readings, whether it is an estimate, and when it stops with nothing new. A widget is drawn again at `liveUntil`, when it shows the reading again. All three, or none where there is no estimate. While an estimate moves the file changes with it, at most every 15 s as ever. |
| `windows[].points[]` | How it filled since it began, the oldest first: the last reading of each 120th of it, as a widget is a few hundred dots wide. `afterGap` is there when nobody read it for more than half an hour before that and it is 2 points or more away from where it was, so that no line is drawn over a time of which nothing is known. With less nothing happened that a line could get wrong, as a limit only rises until it is reset. |
| `session` | The one that was used last: where, the model that it used most, and all that it ever used. Absent for an account that never had any. |
| `totalTokens` | Of every kind, with what was read from the cache and written to it. (`tokens.todayTotal` of the API is without.) |
| `days[]` | The last 90, which is as far back as a widget can be set to show, the oldest first. One on which nothing was used is not there. |
| `days[].costUSD`, `models`, `projects` | What it cost, and how much of that was which model and which project. A request that says no model or no folder is only in `costUSD`. |
| `projects[]` | Every one that is in a day here, by name: what a person can choose from. `id` stands for the project in this file and in no other place. It stays the same, so that a widget can be set to it, and says nothing of where the project is. `name` is what `/v1/usage` has. |

Each widget adds up what it was set to show: the top projects of a week are the sums of `projects` over
today and the six days before it, and all accounts the sums of all of them. Nothing is in it twice, so
it stays small and the numbers agree.

Its size is mostly the projects': some 45 bytes for each, and 25 for each day on which it was used. A
window is 5 kB at most, and all of it around 100 kB for somebody who works on many things.
