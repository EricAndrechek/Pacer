# What people set up

Everything a person says that decides a number or a notice is a setting in the store: which
projects are one, colours, budgets, collections, alerts and a few switches. This page has every
one of them. The types are in `crates/domain/src/settings`, and a test reads every example here.

A setting is a record of the store ([`record-format.md`](record-format.md)): a name, where it
holds, a value, when it was said and by which store. The latest change of a name stands, on every
machine. It is not an event that can be read again somewhere, so **a name or a field here never
changes its meaning**. One can be added.

## Every setting

- **The name** is a word, and after it, joined with `/`, what the setting is about. `%` and `/`
  inside such a part are written `%25` and `%2F`, as in a record's key.
- **Where it holds** goes with the name, and nobody chooses: _everywhere_, or on _this computer_
  where a path or a switch means something on one only.
- **The value** is an object, so that it can get more fields, or where it is only yes or no, or a
  moment, just that. A field that is not there means that nothing was said about it.
- **Fields nobody here knows are kept** and passed on. A value that cannot be used (a newer
  Pacer's, or one that breaks a rule below) is kept too, and counts as if nothing was said.
- **Removing a setting** is a change to the value `null`: what is the rule without it holds again.
- `on` is `true` where it is missing. Something that is switched off keeps the rest of what was
  typed.
- Dollars and tokens are numbers above 0 and below 10¹⁵, percentages whole numbers from 1 to
  100, moments UTC milliseconds since 1970, colours `#` and six hexadecimal digits.

## Projects

A project is named by its id (`git:github.com/acme/app`, or `folder:<writer>:/w/notes`). Which one
it is shown as can change: its repository moves, or somebody joins it with another. So a setting
is looked up by every name of a project: what was said of the name it is shown as holds, and where
nothing was ever said of that, what was said last of any other name of it. A removal was said too.

What Claude Desktop's agents did is one project on each computer,
`folder:<writer>:Claude Desktop (agent)`, and everything here works for it but a collection's
folders, as it is in none.

### `project.pair/<project>/<project>`: one project, or two

```json
{"name":"project.pair/folder:w1:%2Fw%2Fapp/git:github.com%2Facme%2Fapp","scope":"everywhere","value":{"one":true,"other":"git:github.com/acme/app","project":"folder:w1:/w/app"},"at":1766000000000,"writer":"w1"}
```

With `one`, `project` is part of `other`, and both are shown as that one. Without, they stay two,
whatever Pacer would work out. In the name the two are sorted, so there is one word about a pair.
The latest word about any pair is heard first, and an earlier one that goes against it is not.
Removed, Pacer's own rule decides.

### `project.color/<project>`

```json
{"name":"project.color/git:github.com%2Facme%2Fapp","scope":"everywhere","value":{"hex":"#2f80ed"},"at":1766000000000,"writer":"w1"}
```

`hex` is the colour that somebody chose. Without it a client has one of its own making for each
project. `seed`, 16 hexadecimal digits, is what the Mac app before this core made that of, as a number:
`{"seed":"85944171f73967e8"}` alone says no more than that. [The import](import-mac.md) writes it beside
what is there. A change that does not say it keeps it, and so does taking the colour back.

### `project.budget/<project>`

```json
{"name":"project.budget/git:github.com%2Facme%2Fapp","scope":"everywhere","value":{"day_usd":20.0,"on":true,"week_usd":80.0},"at":1766000000000,"writer":"w1"}
```

One of the two amounts, or both. A day is the calendar's, a week is today and the six days before
it. The budget is used up when as much as it was spent, and an [alert](#alerts) says that once a day
for each of the two.

## Collections

A collection is a way to look at some projects together. A project can be in several, and nothing
is counted differently because of one. The `<id>` is made up by whoever makes the collection, at
random and for good; the others refer to it.

### `collection/<id>`

```json
{"name":"collection/c1","scope":"everywhere","value":{"except":["git:github.com/acme/legacy"],"hex":"#eb5757","inside":["c2"],"name":"Acme","order":1,"projects":["git:github.com/acme/app"]},"at":1766000000000,"writer":"w1"}
```

`name` is what it is called. They are listed by `order`, the largest first and 0 where it is
missing, and then by name. It holds `projects`, what the collections `inside` hold, and what its
folders say, less `except`, which is taken out last. One that contains itself, around however many
corners, gets nothing more by that, and an id that belongs to no collection holds nothing.

### `collection.folders/<id>`

```json
{"name":"collection.folders/c1","scope":"machine","scope_of":"w1","value":{"folders":["/w/acme","/w/**/acme-*"]},"at":1766000000000,"writer":"w1"}
```

On this computer. Every project whose own folder is one of these, or is inside one, now or later.
A project's folder is that of its repository; for a worktree that of the repository it belongs to.
One with a `*` or `?` in it is a pattern for the whole of a project's folder: `*` is anything but
`/`, `?` one such character, `**` anything, and `**/` any number of folders or none. Folders are
whole paths: `~` means something to a shell only.

## Accounts

### `account.name/<account>`

```json
{"name":"account.name/anthropic%2Facme","scope":"everywhere","value":{"name":"Work"},"at":1766000000000,"writer":"w1"}
```

What the person calls an account. Every answer that names one uses it, whatever a login, an
organization or an account switcher calls it. Without one it is what those say, and where they say
nothing, `Account ` and the end of its id.

## Alerts

An alert is said once for each limit and account until the limit resets, or once a day. Whether a
computer says any is its own matter (`alerts.on`); what there is to say holds everywhere.

`crates/alerts` judges what there is to say, and the daemon has the system show it, after each write
that can matter (`crates/daemon/src/alerts.rs`):

- **Nothing is said of what was before.** When a limit, a day or a project is first seen, that only
  says where it stands. So the first start, a history that is read in and turning alerts on are
  silent, and so is a limit that was full and reset again while the computer slept.
- **What was said is kept** in the store, in a place that no answer and no export has, and is written
  before the notice is shown: a daemon that starts again says nothing twice, at worst once too little.
  Turning alerts off forgets it, and takes away the notices that can still be seen.
- **A notice goes** when its limit resets, also if nothing else happens then.
- **An early reset** is said once lower levels are believed (`gate::believe`: at once from a poll,
  else up to ten minutes) and have stayed for four more, of the account that is in use. It says
  whose doing it seems to be: the provider's where other accounts fell too, somebody's own where
  only this one did. A limit of which only some was given back has no notice: it was not reset.
- **A login that ends** ([online](online.md#when-a-login-ends)) is said three days before its
  end, a day before it, and when its account is signed out, each once for each login (by its end):
  "Pacer: Work login ends in 3 days" with "Renew with `cswap login 1` before then.", and "Pacer: Work signed
  out" with "Renew with `cswap login 1`." Of every account whose login Pacer knows the end of: the
  one in use, those that claude-swap parked, and those seen only before. Unlike a limit, a login
  first seen within the three days or signed out, as at the first start, is said at once: work is about to
  stop, and nothing else says so. Its switch is `alert.login`; off, the notices that can still be
  seen are taken away, and turned on again it says where each login stands.

### `alert.limit/<agent>/<limit>`: how full a limit is

```json
{"name":"alert.limit/claude-code/week","scope":"everywhere","value":{"at":[75,90],"on":true},"at":1766000000000,"writer":"w1"}
```

`<limit>` is the `identity` that [the API](api.md) gives a limit: `week`, or `week|Large|`
for one that counts one model. It is for that limit of every account. `at` can be empty, which is
as good as off. **Where nothing was said**, a limit that counts everything has `[75]` and one that
counts only some models nothing. One whose limit is gone waits for it to come back.

A limit that the provider only numbered is another one by name once its name is known (`week|Saga|`
for `week|model-7|`). What was said of either holds for it: first what is said of the name that it
is shown by, else what was said last of another one. It is the same with `alerts.muted_until`, and
what the person was told under the number is not told again under the name.

### `alert.rule/<id>`: a rule of somebody's own

```json
{"name":"alert.rule/r1","scope":"everywhere","value":{"above":300.0,"account":"anthropic/acme","metric":"week_cost","name":"Busy week","on":true},"at":1766000000000,"writer":"w1"}
```

| `metric` | `above` is |
| --- | --- |
| `day_cost` | dollars spent today |
| `week_cost` | dollars spent today and in the six days before |
| `day_tokens` | tokens of today that no cache had: `in` and `out` |

It is said when `above` is reached. With `account` it is about that one, else about all together.
The `<id>` is made as a collection's is. A metric of a newer Pacer's is kept and says nothing here.
How full a limit is has one place, `alert.limit`, so that no two can disagree.

### `alert.estimates`: how full a limit likely is, between readings

```json
{"name":"alert.estimates","scope":"everywhere","value":{"on":true},"at":1766000000000,"writer":"w1"}
```

On, the percentages of `alert.limit` are also judged on the live estimate of a limit
([live-estimate](live-estimate.md)), in whole points: "7-day usage is estimated at 76% (threshold
75%)." A line that an estimate crossed and then a reading, or the other way round, is said once.
Only those percentages, never a reset or anything else, which wait for readings; only of the window
that was read last; not while the estimate stands down, and not where its rates are another
account's (basis `tier`). What estimates reached is kept apart from what readings reached, so an
estimate that the next reading puts lower is no fall. **Where nothing was said** it is off. The
import takes it from the Mac app's "Alert from: Readings and live estimates".

### `alert.day_cost`, `alert.reset`, `alert.early_reset`, `alert.day_summary`, `alert.login`

```json
{"name":"alert.day_cost","scope":"everywhere","value":{"on":true,"usd":50.0},"at":1766000000000,"writer":"w1"}
{"name":"alert.reset","scope":"everywhere","value":{"on":true},"at":1766000000000,"writer":"w1"}
{"name":"alert.early_reset","scope":"everywhere","value":{"on":false},"at":1766000000000,"writer":"w1"}
{"name":"alert.day_summary","scope":"everywhere","value":{"hour":21,"on":true},"at":1766000000000,"writer":"w1"}
{"name":"alert.login","scope":"everywhere","value":{"on":false},"at":1766000000000,"writer":"w1"}
```

| | Says | Where nothing was said |
| --- | --- | --- |
| `alert.day_cost` | that today cost as much as `usd` | off, 50 |
| `alert.reset` | that a limit was reset when it was due | off |
| `alert.early_reset` | that the provider reset a limit before that | on |
| `alert.day_summary` | what today came to, once after `hour` (0 to 23) if there was anything | off, 21 |
| `alert.login` | that an account's login ends within three days, that it ends within one, and that it was signed out | on |

### `alerts.on` and `alerts.muted_until/<agent>/<account>/<limit>`

```json
{"name":"alerts.on","scope":"machine","scope_of":"w1","value":true,"at":1766000000000,"writer":"w1"}
{"name":"alerts.muted_until/claude-code/anthropic%2Facme/week","scope":"machine","scope_of":"w1","value":1766300000000,"at":1766000000000,"writer":"w1"}
```

On this computer. `alerts.on` is whether it says any alert at all: off where nothing was said, as a
system asks the person first. `pacer setup --alerts` does that and turns them on
([setup](setup.md#alerts)). The other is “mute until reset”, the button of an alert: nothing is
said of that limit of that account before the moment. One that is over means nothing, and the next
mute takes its place; a limit that is reset before the moment takes its mute with it. The account's
part is empty where nobody knows whose the limit is.

## Switches

On this computer, `true` or `false`. One with any other value is off, as nobody here knows what
that would turn on. Each has a command that also says how things stand.

```json
{"name":"online.desktop","scope":"machine","scope_of":"w1","value":true,"at":1766000000000,"writer":"w1"}
```

| | | Where nothing was said |
| --- | --- | --- |
| `online.limits` | the daemon asks the provider how full the limits are | on |
| `online.prices` | the daemon looks for new prices | on |
| `online.keychain` | it may read Claude Code's login in a Mac's keychain for that | on |
| `online.desktop` | it may read Claude Desktop's logins on a Mac for that, with Desktop's key in the keychain, which brings up a dialog ([online](online.md#claude-desktop)) | off |
| `update.automatic` | the daemon installs new versions | on where the install script put Pacer |

## The local API

### `api.port`: where other programs can ask

```json
{"name":"api.port","scope":"machine","scope_of":"w1","value":{"address":"127.0.0.1","on":true,"port":7223},"at":1766000000000,"writer":"w1"}
```

On this computer. While it is `on`, the daemon answers [the local API](api.md) there, beside its
socket. **Where nothing was said** it is off, and a field that is left out is as the Mac app has
had it: `port` 7223, `address` `127.0.0.1`.

- `port` is from 1 to 65535.
- `address` is one of this computer, or a name of it: `127.0.0.1` for programs on this computer,
  `0.0.0.0` for every network that it is in, or the one that it has in a private network. Without
  `http://` and without a port. One that this computer does not have at the moment is kept, and the
  daemon waits for it.
- **At an address that others can reach, and without a token, they can read what you used, when, in
  which projects and with which accounts.** Whoever sets it decides that, and nothing is
  refused for it.
- **The token is not here**, as settings are copied, shown and exported. It is in a file of its own:
  `pacer config token`, or [`/v1/api-token`](api.md#v1api-token).

## Claude Desktop

### `desktop.folders`: where else it keeps its sessions

```json
{"name":"desktop.folders","scope":"machine","scope_of":"w1","value":{"folders":["/w/Claude-Acme"]},"at":1766000000000,"writer":"w1"}
```

On this computer. Pacer finds Claude Desktop by itself where programs on a Mac keep what is theirs.
Somebody can have another one with a folder of its own (`--user-data-dir`), and that folder is
named here: the one that has `local-agent-mode-sessions` or `claude-code-sessions` in it. It is then
read as the others are, on any system. **Where nothing was said** there is none.

- Folders are whole paths.
- A change holds at once. One that is taken out is not read any more, and what was read of it
  stays.
- One that is not there, as on a disk that is not connected, stays in the setting and is read when
  it comes back, half an hour later at most. `pacer doctor` names it.

## Several logins

### `spare.folders`: work that waits for spare capacity

```json
{"name":"spare.folders","scope":"machine","scope_of":"w1","value":{"folders":["~/work/acme","/w/batch"]},"at":1766000000000,"writer":"w1"}
```

On this computer. Somebody can have several Claude logins and a program that moves this computer
from one to the next. The sessions in the folders named here run only while another login still has
a real reserve, which that program says; the last of it stays for everything else. What counts as
one, and what such a session hears, is in [gate.md](gate.md#work-that-waits-for-spare-capacity).
**Where nothing was said** there is none, and nothing is any different.

- Folders are whole paths, or start with `~/`, which is this computer's home folder (`~` alone is
  all of it). Everything inside counts. A folder does not have to be there.
- A git worktree that is beside the folder and not in it is another folder: name it as well.
- A change holds at the next look: within about a minute for a session that works, and five for one
  that waits.
- Without a program that says whether there is spare capacity **that work never runs**. `pacer
  doctor` says so.

```sh
pacer config set spare.folders 'folders=["~/work/acme"]'
pacer config unset spare.folders
```

## The menu bar

### `menubar`: what it shows

```json
{"name":"menubar","scope":"everywhere","value":{"chips":[{"show":"icon"},{"limit":"week","show":"used"},{"account":"anthropic/acme","limit":"week|Large|","show":"used"},{"show":"cost_today"}],"icon":"rings","icon_limit":"week","rings":["week","week|Large|"]},"at":1766000000000,"writer":"w1"}
```

Everywhere: what somebody chose to see at a glance they want on the next computer too. It is the
menu bar of the Mac app, and a tray of another system reads what it can draw of it. **Where nothing
was said**, and of each field that is not there, each has its own.

| Field | |
| --- | --- |
| `icon` | How the icon shows a limit: `gauge`, `ring`, `dot` or `rings`. |
| `icon_limit` | Whose use the icon shows, of those but `rings`: a limit by the `identity` that [the API](api.md) gives it. |
| `rings` | The limits that `rings` draws, from the outside in. The Mac app draws the first three. |
| `chips` | What stands there, in this order. An empty list is nothing, and no item in the menu bar. |

A chip has `show`, and for `used` the `limit` too:

| `show` | |
| --- | --- |
| `icon` | The icon. |
| `used` | How full `limit` is. With `account`, of that one, whichever is in use; else of the one in use. |
| `cost_today`, `tokens_today` | What today cost, and its tokens. |
| `model` | The model used last. |

A word of a newer Pacer's is kept, and shows nothing here. `account` is written as it is stored,
`anthropic/…`, and [the API](api.md#v1settings-and-v1settingsnameabout) calls it as it calls
accounts everywhere.

## What Pacer tells its makers

### `telemetry.crashes` and `telemetry.usage`

```json
{"name":"telemetry.crashes","scope":"everywhere","value":true,"at":1766000000000,"writer":"w1"}
{"name":"telemetry.usage","scope":"everywhere","value":false,"at":1766000000000,"writer":"w1"}
```

The two switches of [reports](reports.md): crash reports and performance, and usage data. `true`
or `false`, and one with any other value is off. **Where nothing was said** both are on, as decided,
in the Mac app too, and nobody who did not turn one finds it written as said. But the program in
the app sends nothing until the app has carried each switch that was off in it before, and says
both are off until then ([reports.md](reports.md#in-the-mac-app)).

Everywhere, as it is the person's choice whom they tell what: a no said on one computer holds on
the next one, and on the one that is set up anew. A process started with `PACER_TELEMETRY=off` or
`DO_NOT_TRACK=1` sends nothing whatever they say. `pacer telemetry` changes them too, and
[reports.md](reports.md) has why a copy of them is kept in a file beside the store.

**Where nobody can say which came first, a no wins.** A switch is turned on only by somebody who
does that: the app's switch, `pacer telemetry on` (or `crashes on`, `usage on`), a `PUT` of `true`,
or a `true` typed into the settings file where Pacer saw it say otherwise, if no file that Pacer
wrote there said yes to that switch. So:

- **A `true` in a file that Pacer has no record of** (below), as in dotfiles from another computer
  or in a file that a tool put in its place, is not taken in. It stays in the file as it is, and
  what holds is what the store has. A `false` there is taken in, also over a yes in the store.
- **A `true` that Pacer wrote in the file before, put back** after that switch was turned off, as by
  `chezmoi apply` of an older copy, a `git checkout` or a backup, is not taken in either: nobody can
  tell it from one that somebody typed. It stays off, `pacer config` says at its line how to turn it
  on (`pacer telemetry usage on` or `crashes on`, or the app's switch) until the file is changed
  again, and Pacer
  writes the store's `false` there again. A `true` typed where no file that Pacer wrote said yes to
  that switch is taken in, and a `false` is taken in wherever it is new, from an older copy too.
- **A no in the copy beside the store that is later than the store's yes** is stored at the first
  look of the next daemon or command: one that an older Pacer was told, which knew only the copy,
  as after a downgrade, or one that the store could not take then.
- **An "off" holds at once,** also when the store cannot take it then ([reports.md](reports.md)).

## Reading and changing them

`pacer projects` and `pacer config` in a terminal, the routes under
[What people set up](api.md#what-people-set-up) for programs, the Mac app's Settings, and the file.

## The file

Every setting that somebody said is also in one file, which can go in somebody's dotfiles and come
with them to the next computer. What is changed in it holds, and what is changed anywhere else is
written there.

**Where it is:** `settings.toml` in `$XDG_CONFIG_HOME/pacer`, or in `~/.config/pacer` where that is
not set, on every system with a home, macOS too, as that is where the tools for dotfiles look. On
Windows it is `%APPDATA%\pacer\settings.toml`. `PACER_CONFIG_DIR`, a whole path, puts it in that
folder instead; `PACER_DATA_DIR` alone puts it in that folder too, so that a Pacer told to keep
everything in one place does. `pacer config path` says where it is.

**What is in it:** each setting that was said, and nothing that holds only because nobody said
anything. Not `alerts.muted_until`: a button sets it for an hour or a day and it ends by itself,
which in somebody's dotfiles would be a change every time. **No setting holds a password, a token or
a login,** so the file never has one: the API's token is a file of its own. It does name projects,
folders and accounts, so look at it before you put it anywhere public.

### How a setting is written there

A setting's name is its place in the file. The parts of its word are tables, and so is each part of
what it is about, quoted: `project.color/git:github.com/acme/app` is
`[project.color."git:github.com/acme/app"]`. A value with fields is that table, and a value that is
only yes or no is the last key, as `crashes = false` under `[telemetry]`. Those of this computer
alone are under `[computer."<its name>"]`, with the name Pacer gives it (on a Mac its Computer Name,
elsewhere its host name), and its `id`, which Pacer writes: that of the computer's store and of the
file the store is in, as the `store` of its `machine` record has it
([record-format.md](record-format.md)). That id, and not the name, makes the table that
computer's. A store that was copied to another computer keeps its own id, as its records do, but
is in another file there, so each of the two has a table of its own.

```toml
# Pacer's settings. What is set anywhere, as in the app or with `pacer config`, is written
# here, and what is changed here is taken in. Each one, and what this file is:
# https://github.com/EricAndrechek/Pacer/blob/main/core/docs/settings.md

[project.color."git:github.com/acme/app"]
hex = "#2f80ed"

[alert.limit.claude-code.week]
on = true
at = [75, 90]

[menubar]
icon = "rings"
chips = [
  { show = "icon" },
  { limit = "week", show = "used" },
]

[telemetry]
usage = false

[computer."Acme laptop"]
id = "w1"

[computer."Acme laptop".api.port]
address = "127.0.0.1"
on = true
port = 7223

[computer."Globex desk"]
id = "w2"

[computer."Globex desk".desktop.folders]
folders = ["/w/Claude-Globex"]
```

A pair of projects is `[project.pair."<one>"."<other>"]`, the one that sorts first first. Numbers
are TOML's, whole or not, as the setting takes them, and every example on this page goes into the
file and comes back out as it was (a test does that).

### How it is kept

- **Pacer writes it after every change,** from wherever it came: the app, `pacer config`, the API.
  The daemon does that, and where none runs, each command that reads or changes a setting. Only
  what changed is written: comments, order and empty lines stay where they are.
- **What is changed in it is taken in.** The daemon watches it, and a second after the last change
  reads it: each setting there that is not what the store has, and that somebody changed since
  Pacer last saw the file, is stored, as said then, so the latest change wins wherever it was made.
  Without a daemon, the next command that reads a setting does it. What Pacer wrote itself is not
  taken in again.
- **Only what stays as it is is taken in.** Before a look takes in anything, it reads the file a
  second time, a second later, and takes in nothing unless the two are the same: a tool that writes
  it bit by bit leaves for a moment a file that can be read and says what nobody meant, `usd = 2`
  of `usd = 250.0`. What it then says is taken in at the next look.
- **Pacer keeps a record of each file it saw:** the text as it last read or wrote it, and which of
  the two switches of reports a file it wrote there ever said yes to, in `settings-file.json` in
  its data folder, by where the file is after every link and by the disk it
  is on, for the last 16 places. It reads that again at every look, as a command keeps the file
  too where no daemon of its version runs, and a shell with other variables can name another file.
  Only against a record can Pacer tell what somebody changed. Before it writes the file it puts in
  the record what it is about to write, so a file that says that is its own, also where Pacer ended
  before it could write that it had, as a daemon that is stopped can: what was set after it is not
  taken back by it. Where the file is not there, as one that was
  deleted, the record is of no disk, so no file that is there later matches it, nor the older
  record of the same place: the store holds.
- **Without a record, the store holds.** Of a file that Pacer has no record of, as one that a link
  leads to now and did not before, one on another disk, or somebody's dotfiles from another
  computer, nobody can say whether it is older or newer than the store. It fills only what the
  store has no word of at all, and a setting that was taken back is a word too. The rest is written
  as the store has it. But a no to telling Pacer's makers wins ([above](#telemetrycrashes-and-telemetryusage)).
- **A line that is missing changes nothing,** whether somebody took it out, a tool put another file
  in its place, or it is not written yet: what the store has is written there again. A table that
  is missing, as this computer's in a file from another one, is written again too. To take a
  setting back to what holds where nobody said anything, use `pacer config unset <name>`, the app,
  or `DELETE` at the API, and Pacer takes the line out.
- **Each computer reads and writes its own table** under `[computer]`, the one with its id, and
  leaves the others as they are, whatever they are called. A table of the computer's name without an
  id, as one you wrote, it takes as its own once and writes its id into. One of its name with another
  id it takes as its own, and writes its id over that one, where its store has nothing of this
  computer yet: as a store made anew after its data folder was deleted. Where its store has, or
  another computer's table has the name, as two laptops both called "MacBook Pro" can, its own is
  called `"<its name> (<id>)"`, and `pacer config` says so at the other one's line: move what you
  want from that one into yours. When a computer is renamed, as macOS does with "… (2)", its table
  goes with it if there is none of the new name yet; if there is one, its own keeps the old name.

### What can never take your settings

No state that the file can be in takes back a setting or turns one on that nobody turned:

- **A file that is not there,** or is empty, or has only comments, is written anew from the store.
- **A file that lacks lines,** as one that `chezmoi apply --force`, a `git checkout` or a `cp` of
  another computer's file put in its place, changes nothing that it lacks, and what it lacks is
  written there again. What it says otherwise than the store is taken in only where it is said
  above.
- **One that cannot be read as TOML,** as one that is half written or half typed, changes nothing,
  and is left as it is until it can be read. `pacer config` and `/v1/settings` say on which line.
  One that can be read but is being written is taken in once it stays as it is.
- **A line that cannot be used,** as a value that breaks a rule above, a name this Pacer does not
  know, or one of this computer at the top of the file, is said by its line and left as it is. The
  rest of the file holds, and so does what the store had of that setting, also when it was in its
  own place before and was moved: it is not written there again while it is in the wrong one.
- **One that Pacer cannot write,** as a read-only one that a tool such as Nix makes, is still read.
  What is changed elsewhere then holds but is not in the file, and `pacer config` says so.

### With the tools for dotfiles

The file is written whole beside itself and moved over it, so nothing ever reads half of it.
Through a link, as GNU Stow and yadm make, Pacer writes the file the link leads to, and the link
stays. A link that leads nowhere is left as it is, and said. chezmoi keeps a real file: Pacer
writes it, `chezmoi re-add` takes in what it changed, and `chezmoi apply` brings yours from another
computer, which Pacer then takes in. An older copy that `chezmoi apply` or a `git checkout` puts
back is taken in as any change is, but for a yes to telling Pacer's makers that Pacer wrote there
before: that stays off ([above](#telemetrycrashes-and-telemetryusage)). With Stow, link the file before Pacer has written one, or Stow
finds it there and stops.
