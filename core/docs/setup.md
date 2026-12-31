# `pacer setup` and `pacer doctor`

`crates/pacer/src/setup` and `crates/pacer/src/doctor`. `pacer setup --help` has the options; this
says what is behind them.

## What setup changes

| What | Where | Taken back by `--remove` |
| --- | --- | --- |
| two entries that turn the plugin on | `settings.json` of each Claude Code folder | to the byte; what was changed since stays |
| eight variables and a command with which Claude Code tells of its requests ([telemetry](telemetry.md)) | `env` and `otelHeadersHelper`, same file | the same |
| the statusline step, if it is needed | in front of `statusLine.command`, same file | the same |
| the service, where systemd runs | `~/.config/systemd/user/pacer.service` | yes |
| the service [on a Mac](#the-service-on-a-mac) | `~/Library/LaunchAgents/com.ericandrechek.pacer.core.plist` | yes, with its log |
| lingering, on a computer without a screen | systemd | if setup turned it on |
| the plugins, the step, `inbox/`, `telemetry.json`, `pacer-headers.json`, `setup.json` | Pacer's own folder | yes |
| `reports/`, `prices.json`, `room.json`, which the service makes | the same | yes; only a no in `pacer telemetry` stays (`reports/switches.json`), or the next setup would undo it |
| the store, which has the history, and `limits-asked.json`, which says [whose the work after it is](online.md) and when the server may be asked again | the same | no |
| (Claude Code's own note of the plugin) | `plugins/*.json` there | by `claude plugin marketplace remove pacer-local` |

It shows all of it, and then asks once. Where it sets up a service, it also says what that one asks
servers for ([online](online.md)) and tells us ([reports](reports.md)), each only if it is on and this
build does it: the login is mentioned only where there is a login file. `--yes` is the consent for
scripts. Without a terminal and
without `--yes` nothing is changed and the exit code is 2.

**`setup/claude.rs`, `change` is the only place in Pacer that writes to Claude Code's settings,**
and only what the person has just seen: a file that changed in between is not written. A build for
development also refuses to change anything outside the folder that `PACER_SETUP_ONLY_IN` names, so
nobody's own Claude Code runs a build that is being tried out.

## For a program that asks the person itself

`pacer setup --json` says what there is and what it would change, and changes nothing. With `--yes` it
does that and nothing else, and says how things are then. The Mac app's screen is made of this: it
asks once for each switch, so it always says all of them (`--limits` or `--no-limits`, `--agents` or
`--no-agents`, `--background-requests` or `--no-background-requests`). The exit codes are those without `--json`, but for 0 where it only looks. Where there
is no answer at all, the reason is on stderr, as ever. Alerts are not part of it: whoever shows a screen
asks the system itself and sets [`alerts.on`](settings.md#alerts).

```json
{"schemaVersion":1,"version":"0.1.0","claudeCode":"2.1.353",
 "command":{"path":"/usr/local/bin/pacer","isThis":true},
 "limits":{"on":false},"agents":{"on":false},"statuslineStep":false,
 "requests":{"on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json"},
 "changes":[{"path":"~/.claude/settings.json","adds":["\"enabledPlugins\": { \"pacer-readings@pacer-local\": true }"],"removes":[]}],
 "byHand":[],"ownFiles":"~/Library/Application Support/pacer-core"}
```

| Field | |
| --- | --- |
| `claudeCode` | The version that was used here last. Absent where none ever was. |
| `command` | The first `pacer` on the PATH, or else in the folders where the plugin for agents looks for one, and whether that is this program. Absent where there is none. |
| `limits`, `agents` | Whether each plugin is `on`, and the `trouble` that keeps it from working or would, in a sentence. |
| `requests` | Whether Claude Code tells Pacer of [each request](telemetry.md) now (`on`), and `why` not, or why it will not once the changes are made: `other`, as somebody else's telemetry is set up, with the `name` of what says so and the `path` of the file that it is in (absent where it is in this program's environment); `no-service`, as nobody would listen; `old`, as this Claude Code does not say enough; `declined`, as the person said no. There is no `why` where nothing speaks against it. `trouble` is what keeps Pacer from listening, in a sentence. |
| `statuslineStep` | Whether a statusline has Pacer's step in front of it now. A statusline is not needed, so this is no fault. |
| `changes[]` | What would be put into a settings file (`adds`, each entry as JSON, and `inFront` of the statusline's command) and taken out of it (`removes`). `linkTo` is where it really is, if `path` is a link. |
| `byHand[]` | A file that is left alone, `why`, and all that is to be in it. |
| `ownFiles` | The folder that Pacer's own files would be written to. Absent where they are there. |
| `done` | Only with `--yes`. `isAll`: nothing is left to do for anybody. `failed[]` has what was not done: `about` (`settings`, `service` or `linger`), the `path` of a settings file, and `why`. |

Paths below the home folder begin with `~`.

## Where setup works

It refuses, in one line that says why and what to type, a data folder that is not the person's own,
that its group or others may write in, or below a folder that others can change so that they could
take it away and put theirs there (a folder with the sticky bit, like `/tmp`, is fine for one that
is one's own). What goes in it is run by Claude Code (the plugins), so whoever can change it runs
code as the person. `pacer doctor` says the same, and gives `chmod 700` only where the person may do
it. A folder of one's own that others may look into is narrowed to 700, as the install script makes it.
A folder whose path is too long for the daemon's socket in it (over a hundred letters) is refused the
same way, before anything is written.
`PACER_DATA_DIR` has to be a whole path: from every command, a relative one is refused, as it would be
another folder wherever the program is run (the statusline step and the plugins ignore it). As root
with a home folder that is somebody else's (by `sudo`, or in a container that has it from outside), every
command that writes says no: root's files in it would not be the person's to change, and a folder of
root's would keep their own Pacer out. The exceptions are a `PACER_DATA_DIR` that was given, and a data
folder there that is root's already. `pacer setup` has none, as it also writes Claude Code's settings.
A settings file that is a pipe, a device or a folder is "not a file", and is not
read.

## Claude Code's settings

The plugin is turned on as a plugin of a marketplace that is a folder:

```json
"extraKnownMarketplaces": { "pacer-local": { "source": { "source": "directory", "path": "…/pacer/plugins" } } },
"enabledPlugins": { "pacer-readings@pacer-local": true }
```

Not with `env.CLAUDE_CODE_PLUGIN_DIRS`, though that is one entry: where an organization's settings
have `disableSideloadFlags`, Claude Code then ends at its start with an error (2.1.321, 2.1.353).
With a marketplace, no setting of an organization's that was tried does more than keep the plugin
quiet.

Seen with 2.1.321 and 2.1.353, in a container without a network:

- The first `claude -p` and the first session have the plugin. Nothing is asked or printed.
- No copy is made. Each start reads the folder that the marketplace's file names, so new files run
  from the next start on, whatever their version. `claude plugin install` does make a copy, and the
  folder is what runs all the same.
- The start took 650 ms with the plugin and 607 ms without (2.1.353, median of 15). By the variable
  it took 641 ms.
- Claude Code notes the marketplace and the plugin in two lists of its own. Without the settings that
  does nothing. `--remove` asks Claude Code to take it out, after the settings are back: that left
  them byte for byte as they were. Without a `claude` to ask, setup says what stays.

How a settings file is changed:

- The text of the file is changed in place, so order, indents and line ends stay. Every change is in
  `setup.json` as what was there and what is there now. `--remove` takes back exactly these, and where
  the text around them is another one by now, it takes out the entries themselves.
- A file with comments, or one that is not JSON, is left alone, and setup prints what to add (without
  what is for telemetry, as somebody else's could be in there). So is one that is read-only or somebody
  else's, with all there is to add. A link stays, and the file behind it is changed.
- Nothing secret goes into it, as people share these files: the token for telemetry is in Pacer's folder.
  So its mode stays as it is.
- The step goes in front of the person's line and never around it: `[ -x STEP ] && STEP DATA; ` and
  then their command as it was. It is offered where the plugin cannot work (an old Claude Code,
  settings that forbid plugins) or was on in a session that had answers and told nothing. Someone who
  says no is not asked again; `--statusline` is always possible.
- The plugin for agents is another one, with a question of its own after the first is done. It is
  asked once, and no is the default. `--agents` and `--no-agents` are for scripts; `--yes` alone
  leaves the plugin as it is and says that there is one.
- A plugin that the person turned off in their own settings (`"pacer-readings@pacer-local": false`)
  stays off, `--yes` or not; setup says so in a line, and `--remove` leaves the line as it was.
  `--limits` is their word that they want it after all. `--no-limits` leaves the plugin out, or turns
  it off where it is on, and so does every setup after that until `--limits`.
- An older program does not put back what a newer one set up: setup stops and names `pacer update`.
  `--downgrade` does it on purpose.

## One file

`build.rs` puts the plugins and the statusline step into the program, and for Linux `pacer-gate`
([below](#the-small-program-beside-it)). `install/build.sh` builds both first; a plain `cargo build`
has neither, and setup says so of the step. Each version of a plugin gets a folder
with its own name, and the marketplace's file names the one to use and is written last. Sessions that
run go on with the folder they began with: it is deleted by the first change of version that comes
more than 30 days after another took its place.

**After an update** `setup::refresh(data)` brings the copies to the version of the program, from
`update::after_an_update`: when the daemon starts, after `pacer update` and the install script, and
before `pacer usage`, a bare `pacer` and the commands of the gate, as Homebrew tells nobody and a
container has no daemon. It reads one small file when there is nothing to do. Only the program that
brought the copies renews them: `setup.json` names it by the path of it that an update leaves in
place (Homebrew's link, not a version's own folder, as the service has it), and a program that this
path does not lead to leaves every byte as it was, whatever its version. That is a build for
development, a worktree's, or a second Pacer beside the first (Homebrew's beside the app's): each can
run with the same data folder, and they used to write their own copies in turn, at any command. A
record from before the path was written down is renewed by `pacer setup` alone, which writes it;
`pacer setup` from another program makes the copies that one's. `setup.json` has a mark of each copy:
if somebody has changed one, all of them stay, nothing is said, and `pacer doctor` sees it. An older
version at that path does not put back its copies. The service's unit is not among them: what is in
it comes from the shell setup runs in, so `pacer setup` renews it.

## The small program beside it

`pacer-gate` is beside the program: in Pacer.app beside `pacerd` (and a link to it beside every
link to that), from Homebrew beside `pacer`, and where `install/build-mac.sh` and `cargo build` put
them. It is for agents alone: the skill's `pacer` script asks it for a gate and a status, and the
plugin's hook for its gate, wherever it is beside the program they found, and it has the daemon
run them ([gate](gate.md#the-small-program)). Where it is not there they ask the program, as
before. It finds the program beside itself, as `pacerd` or `pacer`.

The Linux release is one file, so the program carries it, as it carries the statusline step, and
setup writes it beside the program's own file (through every link: `~/.local/bin/pacer-gate` from
the install script), for anybody to run, as the program is. After an update `setup::refresh`
writes the new one in its place; its bytes are part of the mark that tells it is due. As for the
copies, only the program that `setup.json` names does either: another one with the same data folder
writes none beside itself. Nor beside a program of another name than those it finds, which it
would not find, nor into an app, whose signature covers its files. Where the program was moved,
the one beside its old place goes; beside one that is still there it stays. Where it cannot be
written (a folder of root's) nothing is said: agents ask the program. `pacer setup --remove` takes
it away where it is one that a Pacer wrote, as the install script's `--uninstall` has it do.

## The service

A unit of the person's own systemd. It gets the variables of the shell setup runs in that decide which
files are read (`CLAUDE_CONFIG_DIR`, `XDG_*`, `PACER_DATA_DIR`, `TZ`) and a `PATH` with git in it, or
the daemon would keep another history than the commands. A later `pacer setup` from a shell that does
not have one of them keeps what the unit has, works in that folder itself (`--remove` too), and names
what it kept; `TZ= pacer setup` takes one away. Only of a unit that setup wrote. Where the service then
reads another folder of Claude Code's than that shell does, setup, `pacer doctor` and a `pacer usage` that
finds nothing name both and what to type for either way; doctor goes by the service's too, or it would
send people to a setup that finds nothing to do. A proxy and
certificates of one's own go with them (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY` in both
spellings, `SSL_CERT_FILE`, `SSL_CERT_DIR`), without which the service gets no limits, prices or
updates behind a company's proxy: the unit is for the person alone (0600), and setup never prints what
they are. `Restart=always`, because the daemon ends
well when its program was replaced, and the next start is the new one. A daemon that cannot use its
store (a newer one, a damaged file) stays, says why once, looks again every minute and goes on when
it can, so there is no restart loop; it ends when its program was replaced. It ends as well when its
store was moved, deleted or replaced while it had it open (`renew.rs`: another file lies at that path,
or none, at two looks five seconds apart), as an open file can be read for ever wherever it went; the
next start opens, or makes, the one that is there. What it has to store until then it stores in no
other one. A second daemon for the
same folder ends with exit code 1, which `RestartPreventExitStatus=1` has the unit not start again, and
so does one whose folder has too long a path for a socket.

Each part of the daemon (a thread with a name, as `errands` or `renew`) that panics ends all of it with
101, and the service starts it again: a part that was only missing would mean no limits, prices or
updates with all else looking well. A thread that answers (`guest`) is not one of them, as whoever asks
must not be able to end the daemon. After 10 starts within 10 minutes systemd leaves it down
(`StartLimitBurst`). `pacer doctor` then says so, with the reason from the last run in the journal (of
a panic only the place, as the rest can hold anything), and has `reset-failed` before the restart,
without which systemd would say no. Commands need no service and go on.

No file is ever made of what the daemon has in memory (`LimitCORE=0`, and `PR_SET_DUMPABLE` for one
that was started by hand), as the token of a login is in there.

It makes way for what the person works with, as on a Mac: `Nice=5`, `CPUWeight=50` and `IOWeight=50`.
Which of them counts is for the system to say. Where systemd gives each service of a person a share of
the processors of its own (it can since 252), the weight is half that of another service or of an app
that the desktop started, when both want more than there is, and nothing when they do not. Where it
does not, `Nice` is what the kernel goes by. The disk's weight counts only where somebody gave the
person's systemd the disk to share out, and otherwise changes nothing. No limit is set on its memory
or its processors: a first read of years of transcripts needs what it needs.

How often the daemon fell over is for itself to say: systemd and launchd count each end alike, also
one for a new version. Every run writes down when it began and its process, in `daemon.running` in Pacer's folder, and
takes that out again as it ends for a reason (asked to, or for another program or store in its place).
What is left in there of the last day are ends that nobody meant, and from five on `pacer doctor` says so.

After it started the service, setup looks for up to 3 seconds whether it runs and answers. If not, it
does not say "Done": it says why, as far as the journal knows, where to look, and ends with 1.

The path of its program is the one that stays: not a version's own folder at Homebrew. Whether that daemon will also
update Pacer is said before the question, in the words of `pacer update --automatic`.

Without systemd there is no service, and nothing is said about it: every command takes in what is new.
systemd is asked for by its folder `/run/systemd/system` and the person's bus, so a WSL2 with it and
one without it are told apart like any other.

## The service on a Mac

The same in all that is said above but for this (`platform-native/src/launchd.rs` and
`setup/service/launchd.rs`, behind the interface that systemd's has):

- A LaunchAgent of the person's own, started and ended with `launchctl bootstrap` and `bootout` in
  `gui/<uid>`. It is for a `pacer` that is in no app. One in an app (`….app/Contents/…`) adds none, as
  the app starts that (`SMAppService`), and setup says so.
- It runs under `taskpolicy -c utility`, as low as what the Mac app does in the background.
  launchd's `ProcessType` `Background` would keep it to the slow cores, where it hardly runs on a busy
  Mac, and `Nice` changes next to nothing. So `taskpolicy` is the name that macOS may show among the
  things that run in the background; it becomes `pacer` as it starts.
- launchd starts it again ten seconds after it ended, however it ended and for ever: it can neither
  leave out an exit code nor give up. So a second daemon for a folder is tried until the first one
  ends. It leaves the log as it is, and says why it ends only where that is not the last line there
  already. What the service says is in `daemon.log` in Pacer's folder, which starts anew at the first
  start after it has grown to a megabyte. Each line of it starts with the UTC time to the millisecond
  (`2026-12-23T17:49:10.073Z Memory: 30 MB in use, 117 MB at the most.`), as the Mac app's log does,
  so that a reader can tell which run a line is from; a message of several lines is timed on its first.
  Not where stderr is the systemd journal (`JOURNAL_STREAM` names stderr's device and inode), which
  times each line itself and would show the time twice, and not on a terminal, where a person who runs
  `pacer daemon` by hand reads plain lines. Both are looked at once, at the start.
- launchd does not say that a file is another one than it read. So the old service is ended before the
  file is written anew, and one that setup was ended in the middle of is started by the next setup.
  A service of the same name from another file is neither ended nor replaced.
- It runs while the person is logged in at the screen. There is nothing like lingering.

**Where the Mac app counts in the background already,** for the same folder, setup adds no service and
says why: the second of two ends at once, and launchd would start it every ten seconds for ever. One that
an earlier setup added and that is in that state goes; `pacer doctor` names it and sends people to setup.
Whose daemon keeps the folder is known by its process: that of the app's login agent
(`com.ericandrechek.pacer.engine`) is in `daemon.running`. Where the app counts only while it is open, the
service is added as ever, and takes over when the app is closed. `pacer setup --remove` leaves the app's
part alone, and says so and where it is turned off.

**Beside the Mac app** it has nothing in common with it: no port of the app's API (it opens one only
if [told to](settings.md#the-local-api), and says so where another program has it), not the App Group, `~/Library/Application Support/Pacer`, its defaults, `~/.claude/skills/pacer`, nor a name
that the app, its relauncher or its scripts look for. The app's command is `pacer` too. Where that (or
any other) is what a shell finds, setup makes no link and says how this one is called, by its path;
what `pacer doctor` says to type has that path. Setup does not offer the plugin that pauses work there,
as that would ask the app's command, and the app has one of its own. `~/.claude/pace` is the one
folder of both, for the commands of the gate, so a Mac is not told that it can be deleted.

## Alerts

`pacer setup --alerts` has Pacer say by itself when a limit fills, and what else is set
([settings](settings.md#alerts)); `--no-alerts` ends that. Without either, setup leaves it as it is and
does not bring it up.

- **On a Mac** a notice is an app's, so only a `pacer` in Pacer.app can show one, under the app's name
  and with the permission that the app has: whichever of the two asks, the answer is for both. Nothing
  but `--alerts` asks. macOS takes a program for part of an app by the path that it was started by,
  and a shell has a link, so setup starts itself once more by its own path first.
- **On Linux** whatever answers to `org.freedesktop.Notifications` on the person's session bus shows
  them. A desktop asks nobody for permission, and says nothing of a click on the notice itself.
- Where nothing could show one, as on a server, they are not turned on and setup says why. Where the
  person said no they are on all the same: once the system allows it there is nothing more to do.

`pacer doctor` says whether they are on and whether the daemon gets them shown. Where they are off it
says so only on a computer that could show them.

## Taking it back

`pacer setup --remove` first looks into its own unit for the folders that setup was given, as the
next shell need not know them. While a settings file that has something of Pacer's cannot be changed
(it is read-only, or has a comment), all that it names stays and goes on working, and setup says what
to take out: without the service Claude Code would tell of its requests whoever takes that port next.
After that a second `--remove` takes the rest.

`install.sh --uninstall` has the program do that, and takes the program away only if all of it came
back; otherwise it stays and the script says what to run. It reads the data folder from the unit
itself, and goes to the one of its own shell and the usual one after that, if there was a setup. A
program that the script did not bring (Homebrew's, say) and that the service runs keeps its setup: the
script takes its own program away and says how to have the rest taken back. If the program is gone and
the setup is not, it says so and not "not installed".

## `pacer doctor`

Each line is `ok`, `--` (good to know), `!!` (something to do, with what to type) or `??` (could not be
looked at). Exit code 0, 1 and 2 for the worst of them; a line with `--` is no fault.

`--json`: `schemaVersion` 1, `version`, `system`, `kind` (`linux`, `wsl`, `container`, `mac`),
`result`, `checks` (`about`, `state` as `ok`, `note`, `todo` or `unknown`, `text`, `run`) and
`accounts` (`name`, `sources` with the time of each source's last reading, `heardAt`). `state` and
`about` are for programs; the texts may change. A check about `transcripts` also has `counted`, with
`what` (`not_understood` or `uncounted` as in [the notes of `pacer usage`](usage-json.md), `new_number`
for one that is no token, or `broken` for lines that a crash cut off), `lines`, `since` and `until`.

People paste it into issues. So an account is the first eight letters of its id, as `pacer accounts`
has it; a path below the home folder is `~/…`; and no name, address, token, project or session is in it. The levels and
whose they are come from the engine's `limits`, as in every other command.

A path outside the home folder is written whole, as whoever has to act on it (a folder that others can
write in, a data folder on another disk) needs all of it. When one was, the report ends with a line that
says so, and to read it before pasting.

Where Claude Desktop is too, one line says so, and how many sessions its agents had. Where it is
not, nothing does. Each folder that `desktop.folders` names has a line of its own: that it is read,
that nothing of Desktop's is in it, or that it is not there.

Where `spare.folders` names folders, one line says how many there are and whether there is spare
capacity now, and `!!` where no program says so, or none lately: that work never runs then (H3 of
[the gate](gate.md#work-that-waits-for-spare-capacity)). Each folder that is not there has a line.

It takes in what is new before it looks, as every command does, and tries the inbox and the step in
a folder of its own. It repairs nothing.

## Tests

`crates/pacer/tests/setup.rs` ends setup at each of its steps (`PACER_TEST_END_AT`, in builds for
development), among others. `tests/requests.rs` does the same with telemetry, and
`PACER_TEST_LISTENER` stands in for the service there. `tests/launchd.rs` is for the service on a Mac,
with a `launchctl` of its own: a build that is kept to a folder uses no other, as launchd would start
its service for whoever runs the tests. `install/test/setup.sh` runs the released program in Debian, Ubuntu,
Fedora and Alpine: with systemd as the first process and without, after a restart, killed at any
moment, on a full disk, for another person's folder and with settings that are a link into a
read-only store.
