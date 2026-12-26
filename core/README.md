# Pacer core

The Rust engine that will sit under every Pacer UI: design and stages in
[`docs/core-design.md`](../docs/core-design.md), work in #682. Nothing here ships yet.

| Crate | Owns |
| --- | --- |
| `crates/domain` | facts, ids, the [record format](docs/record-format.md), [what people set up](docs/settings.md), the pure rules: which copy wins, whose request it was, cycles, days |
| `crates/ports` | the interfaces (store, sources, clock, credentials, notifications, watching, forecasts); with the `testing` feature, an in-memory version of each and the tests every store must pass |
| `crates/source-claude` | Claude Code: its transcripts and what it says of the limits; the only crate that knows what its files look like |
| `crates/store-sqlite` | the store in one SQLite file, and the only SQL but for the next one; [what it writes to the disk](docs/store-writes.md), and what a power cut can take back |
| `crates/import-mac` | taking in what the Mac app's old store knows, once, and the check that all of it arrived ([the rules](docs/import-mac.md)) |
| `crates/platform-native` | what the operating system does for Pacer; so far, the clock, the time zone, where files are, what changes in them, replacing them whole, being asked to end, systemd, showing a notice, what git says about a folder, and the fastest products of matrices for the networks (Accelerate on a Mac, AVX2 on x86-64) |
| `crates/engine` | what happens, without knowing where anything comes from: taking in what is new, the prices and projects it is counted by, looking at folders, and answering |
| `crates/forecast` | where a limit will stand at its reset, and where today's and this month's spend will stand at midnight and at the month's end, from what this person did before: a pure function of facts and the clock. The daemon answers them at [`/v1/limits/forecast`](docs/api.md#v1limitsforecastaccount), [`/v1/usage/forecast`](docs/api.md#v1usageforecastaccount) and [`/v1/usage/forecast/month`](docs/api.md#v1usageforecastmonthaccount), which nothing shows yet. Which of Pacer 0.9's models it has, and how they compare: [the roster](docs/forecast-roster.md). `pacer forecast-replay` (`--spend` for the day's spend, `--month` for the month's), in no help, scores them on a store. How full a limit is between readings, [the live estimate](docs/live-estimate.md), is here too (`now`): the daemon says it in `/v1/limits`, `/metrics` and the widgets' file, alerts on it where `alert.estimates` is on, and the gate judges it (L5). `pacer forecast-replay --live` scores it on a store |
| `crates/forecast-nets` | pretrained forecasting networks, ported by hand from 0.9 and held to PyTorch's numbers: so far Timestral 5M, and the meter it forecasts. From the bytes of the weights (pinned, with their licence, in `src/pins.rs`, never in the repository) and a limit's readings to where it stands at its reset. Its products of matrices are the kernels it is given, which `pacer` chooses for the machine (`src/nets.rs`). Nothing forecasts with it yet |
| `crates/alerts` | what there is to tell somebody: facts and [settings](docs/settings.md#alerts) go in, notices come out, and what was said is said once |
| `crates/api` | the fields of the [local API](docs/api.md), as the Mac app has them, and of the file that its [widgets](docs/widget-file.md) are drawn from |
| `crates/daemon` | taking in what is new as it comes, also what Claude Code sends of itself ([telemetry](docs/telemetry.md)), answering the API, and having alerts shown |
| `crates/client` | asking the daemon, without ever being kept waiting by it |
| `crates/pacer` | the program: its command line ([`usage`](docs/usage-json.md), [`gate`](docs/gate.md) with the commands around it, which stop work before a limit does, `sessions`, `mode` and `feedback`, [`setup` and `doctor`](docs/setup.md), [`projects` and `config`](docs/settings.md), [`import`](docs/import-mac.md), and `daemon`), and the one place where implementations are chosen |
| `crates/statusline` | the statusline step: a program of its own that keeps a copy of what Claude Code tells a statusline |
| `crates/gate` | `pacer-gate`, without the standard library, as the statusline step: it has the daemon run a gate or a status for agents, and starts the whole program in its own place wherever that would not come out the same ([the small program](docs/gate.md#the-small-program)) |
| `crates/window` | `pacer-window`, the tray icon and window for Linux and Windows, in Slint ([its design](docs/window-design.md)). A workspace of its own: it shows what the daemon answers, and as built it is under the GPL-3.0, which none of the rest may link |
| `plugins/claude-readings` | the Claude Code plugin that reports the limits after each answer ([the inbox](docs/inbox.md)) |
| `plugins/claude-agents` | a second one, off unless chosen, that pauses Claude's work before a limit and starts it again. The skill in it is the one place of what agents are told of `pacer` |
| `crates/online` | the one way to a server: HTTPS, with the only TLS in here. Absent from a build without the feature `online` |
| `crates/reports` | what Pacer tells its makers when it crashes and once a day, and how somebody says no ([reports](docs/reports.md)). Absent without `online` too |
| `crates/update` | the [update feed](docs/update-feed.md), its two signatures, and a newer program taking the place of this one |
| `crates/sign` | `pacer-sign`, which writes and signs that feed |
| `install` | the install script, the release builds for Linux and for Pacer.app, and tests in containers |
| `xtask` | the checks below that the compiler cannot make |

The crates still to come, and what each may use, are in `xtask/src/edges.rs`.

## Commands

From `core/`:

```sh
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --check
cargo xtask check
cargo xtask licences   # writes licenses.txt again, after a crate or a feature changed
PACER_DATA_DIR=/tmp/pacer cargo run --release -p pacer -- usage   # reads ~/.claude, writes only there
PACER_DATA_DIR=/tmp/pacer cargo run --release -p pacer -- daemon  # and goes on; Ctrl-C ends it
cargo test -p pacer   # as anybody else builds it: without the updater
cargo build -p pacer --no-default-features   # without any network code
cargo build -p pacer-domain --target wasm32-unknown-unknown   # needs rustup's cargo
node --test plugins/tests/*.test.mjs
```

The window, a workspace of its own (`crates/window`), so that nothing above builds Slint:

```sh
cd crates/window
cargo test                    # on Linux under `dbus-run-session -- cargo test`, for the tray's test
cargo clippy --all-targets -- -D warnings
cargo clippy --target x86_64-pc-windows-msvc --all-targets -- -D warnings
cd ../.. && cargo xtask check window   # its walls, and its own licenses.txt
cargo xtask licences window
```

`cargo test` there draws the window from recorded answers, light and dark, into
`crates/window/target/pictures`. CI runs all of it on Linux (`.github/workflows/window.yml`).

`pacer setup` in such a build changes settings only below the folder in `PACER_SETUP_ONLY_IN`.

On a Mac someone is using, put `taskpolicy -c utility` in front. CI runs the same on
Linux (`.github/workflows/core.yml`), with the toolchain in `rust-toolchain.toml`, and the tests
once more on a Mac when a change is on main.

The program as it is in Pacer.app, for Apple silicon and Intel:

```sh
install/build-mac.sh FOLDER          # FOLDER/pacer
install/build-mac.sh FOLDER native   # for this Mac alone
```

It has the statusline step inside, for both, and neither the updater nor an address to send
anything to. In the app it is called `pacerd`, and is the command line for whoever starts it through
a link called `pacer`. `pacer daemon --help` has the two options with which the app starts it.

The Linux program as it is released, its install script and its updates, with Docker:

```sh
install/build.sh linux-aarch64 FOLDER     # the same bytes wherever it runs
install/test/run.sh FOLDER                # install, update, attack, in four Linuxes
install/test/real.sh OTHER                # two versions of Pacer and its daemon
install/test/service.sh OTHER             # after real.sh: the daemon under systemd
install/test/setup.sh PROGRAM             # setup and doctor; its first lines say of which build
install/test/online.sh OTHER              # the daemon, two logins, and stand-ins for the servers
MACHINE=logins-machine.sh install/test/online.sh OTHER   # whose work it is when logins change
install/test/reports.sh OTHER             # crash reports and usage data, with a stand-in for both
```

## Rules that are enforced

- **A crate uses only what `xtask/src/edges.rs` allows.** A new one needs a line there.
- **No `unsafe`**, except in `platform-native`, `statusline` and `gate` (and in the code that Slint
  generates for the window). The two small programs keep theirs in `sys.rs`, behind functions
  that cannot be called wrongly, and each `unsafe` says why it is sound.
- **The system clock, sleeping and starting processes** belong to `platform-native`
  (`clippy.toml`), but for `pacer-gate`, which links none of ours, not even the standard library,
  and starts the whole program in its own place. Everything else takes a `Clock`.
- **No `unwrap`, `expect` or `panic`** outside tests.
- **One provider's window names** appear only in `crates/source-claude`, and in
  `testdata/gate`, `testdata/api` and `testdata/mac-store`, which record what the Mac app says
  and stores. A limit is data.
- **Network code is in `crates/online` and `crates/update`.** `pacer` without its default
  feature `online` has none, and nothing that would tell us anything, and only our release builds have the one that updates it
  (`self-update`). `cargo xtask check` looks at what each of the three builds is made of.
- **Every copy carries the licences of what is linked into it.** `licenses.txt` is made by
  `cargo xtask licences` from what `pacer` and `pacer-statusline` link in the four release builds
  (normal dependencies, the features of `install/build.sh` and `build-mac.sh`), is checked in,
  and is what `pacer licenses` prints. `cargo xtask check` fails when it is out of date, and
  when a crate comes in under no licence on the short list in `xtask/src/licences/spdx.rs` or
  without a text (`xtask/licences/` has the ones that no crate ships). The window has its own,
  `crates/window/licenses.txt` (`cargo xtask licences window`): it alone may take the GPL-3.0,
  where a crate offers nothing else (Slint), and it ships with `COPYING` beside it.
- **Slint and the trays are in no lock file but the window's.** `cargo xtask check` fails if
  `Cargo.lock` here has one, and `edges.rs` lets nothing else use them.
- **A store passes `pacer_ports::testing::conformance::check`:** any order and any repetition
  of batches gives the same answers as a count from scratch.
- **What the engine costs is counted** (`crates/pacer/tests/cost.rs`): statements, SQLite's
  steps, tables read whole, pages, bytes, files and threads, each to a budget, never a time
  ([cost](docs/cost.md)).

## Rules to keep in mind

- A fact holds only what was observed and cannot change. No cost, project, account or
  local date goes into a request.
- `None` is "not reported". It is never zero, and an unpriced request is never $0.
- What a provider says and Pacer has no field for goes into `extras`, untouched.
- What a source read and did not understand it tells the store (`pacer_ports::Gaps`), with the
  time and the version that wrote it and nothing of the text. Answers get it from there
  (`pacer_engine::missing`), so they say the same whoever did the reading.
- An error is fixed text and a code, never another library's message: it ends up in a log.
- [`docs/later.md`](docs/later.md) lists what is known to be unfinished in the counting.
- Fixtures are invented (Acme, Globex). This repo is public.
