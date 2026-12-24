# Parity reference

The numbers the Rust core is checked against: what the Swift ingest of Pacer 0.9 makes
of a frozen copy of real Claude Code transcripts. Epic #682, issue #686.

Nothing here is real data. The exports hold message and session ids, so they
live in a private folder outside the repo (`~/.local/share/pacer-core-parity/`,
mode 700), never in git or a PR.

## One command

```sh
git worktree add --detach /tmp/pacer-0.9 v0.9.23
PACER_0_9=/tmp/pacer-0.9 core/tools/parity/rerun.sh run1     # Swift ingest into a new store, then export
```

It needs the frozen transcripts first (once; an APFS clone, no extra disk):

```sh
P=~/.local/share/pacer-core-parity; mkdir -p $P/claude && chmod 700 $P $P/claude
cp -c -R ~/.claude/projects $P/claude/        # and ~/.config/claude/projects, if it exists
```

Copy only `projects/`: no settings, credentials or history.

## Check two exports

```sh
python3 -I core/tools/parity/compare.py A.tsv B.tsv   # exit 0 only when identical
python3 -I core/tools/parity/test_parity.py           # fixture test, about a second
```

`compare.py` prints counts by kind of difference and 12-digit hashes of a few
example keys. Never a path, project, session id or message text.

## Check the answers

```sh
export CLAUDE_CONFIG_DIR=<frozen folder> PACER_DATA_DIR=<an empty folder>
python3 -I core/tools/parity/compare_usage.py --pacer core/target/release/pacer --swift swift.sqlite
```

Tokens and cost of every day and model, as `pacer usage` answers them and as the
app's rollups hold them. Exit 0 only when tokens are equal and no cost differs
by more than a hundredth of a cent.

## Check the forecasts' curve fits

```sh
PACER_DATA_DIR=<copy of the core's store> pacer forecast-replay \
    --at-cuts 0.1,0.175,0.25,0.325,0.4,0.475,0.55,0.625,0.7,0.775,0.85,0.925 > cuts.tsv
uv run core/tools/parity/forecast-0.9.py --replay cuts.tsv --db <copy of 0.9's pacer.sqlite>
```

What the core's ports of 0.9's seven fits said at 0.9's cuts of every window, beside what
0.9's own record says they said then: aggregates per kind of limit and fit, against the bar
in `core/docs/forecast-roster.md`. Only ever on copies; the script's header says why.

## Export format (what the Rust side writes)

UTF-8, tab-separated, `\n` line ends, no quoting (no field holds a tab or
newline). Lines starting `#` are header; `compare.py` reads `#raw` only to
show it.

```
#pacer-parity 1
#raw <16 hex> files=<n>        sha256 over sorted "relative path, size" of every file under the raw folder
R <key> <ms> <model> <input> <output> <cache_read> <cache_5m> <cache_1h> <thinking> <finished> <session>
D <day_utc> <model> <rows> <input> <output> <cache_read> <cache_5m> <cache_1h> <thinking>
```

- `key`: `messageId:requestId`. A request without both gets `nokey:<session>:<ms>`.
- `ms`: the request's timestamp as UTC milliseconds since the Unix epoch.
- `thinking`: `-` when the line did not report it (a nil, never 0).
- `finished`: the finished-message marker (`stop_reason` present) as `1`/`0`;
  `-` when the producer does not know. The Swift store keeps none, so its
  exports say `-`, and `compare.py` skips this column where either side does.
- `session`: the session id, `""` when none.
- Rows sorted by plain string comparison of every column; `D` lines sorted by
  (day, model). `D` is derived from `R` (UTC day of `ms`); `thinking` there
  counts `-` as 0.
- Cost, project, account and local date are deliberately not here: they
  depend on prices, aliases and the time zone, which the counting core does
  not own.
