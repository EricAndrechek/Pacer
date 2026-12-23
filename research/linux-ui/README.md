# One screen in four Rust UI toolkits, and in SwiftUI

Which toolkit should draw Pacer's window on Linux (and later Windows)? The same small screen is
built in four, run against the same invented engine on one Linux box and on one macOS box, and
measured the same way. On macOS a SwiftUI version stands beside them as the native reference.
Nothing here ships. Results: [RESULTS.md](RESULTS.md), pictures in `pictures/`.

| Folder | Toolkit | Draws with |
| --- | --- | --- |
| `iced/` | [iced](https://github.com/iced-rs/iced) 0.14 | wgpu (tiny-skia as its fallback) |
| `slint/` | [Slint](https://slint.dev) 1.19, `.slint` markup | FemtoVG on OpenGL (or its software renderer) |
| `gpui/` | [GPUI](https://github.com/zed-industries/gpui) 0.3, from crates.io | wgpu |
| `tauri/` | [Tauri](https://tauri.app) 2.13 | WebKitGTK, a web view |
| `swiftui/` | SwiftUI with Swift Charts and `MenuBarExtra` (macOS only) | Core Animation |
| `shared/` | `pacer-ui-proto`: asking the engine, the words and colours, the tray | |

The screen: the "Rate-limit pace" card with one column per limit of the signed-in account (the
name, "used% / even%", a "+x%/hr" chip, a chart of the used line against the dashed even line from
0% at the window's start to 100% at its reset), a "Today" tile with today's cost, and a tray menu
with each limit as a row ("5H 70%"), Open and Quit. Closing the window leaves the tray; Open brings
it back; Quit ends it.

## What is the same in all four

- **The engine is asked the same way.** `shared/` uses `core/crates/client` to find the daemon,
  and the same one-request exchange for the routes a window needs (`/v1/accounts`, `/v1/limits`,
  `/v1/limits/readings` with `stretch`, `/v1/usage`). The client keeps its exchange private and
  only offers a few questions; a window will need a general `get`, which is the one function here
  that the client would gain.
- **Refresh:** a thread follows `/v1/changes` and asks again when `limits` or `usage` changed, and
  once a minute for the clock (the even line moves with time). Each toolkit only hands the new
  screen to its own thread.
- **The tray** of iced, Slint and GPUI is the same StatusNotifierItem (`ksni`, pure Rust over
  D-Bus) on Linux and the same `tray-icon` menu bar item on macOS: none of the three has one of
  its own. Tauri uses its own (`tray-icon`, which on Linux is libayatana-appindicator over GTK).
- Release builds with the same profile (`strip`, thin LTO), the toolchain of `core/` (1.100.1),
  Inter as the font, the same 900 × 560 window.

## Running it

On a Linux box with X (or Xvfb), a session bus, and the packages in `tools/setup-packages.txt`:

```sh
# the engine with an invented history (bin/dev-invented.py is on the mac/core branch)
git show origin/mac/core:bin/dev-invented.py > bin/dev-invented.py
(cd core && cargo build --release -p pacer) && mkdir -p Vendor/pacerd && cp core/target/release/pacer Vendor/pacerd/pacerd
python3 bin/dev-invented.py ~/d/h            # prints PACER_SOCKET=…; --busy keeps it working

cd research/linux-ui
(cd iced && cargo build --release)           # and slint, gpui, tauri
PACER_SOCKET=~/d/h/data/pacer.sock ./iced/target/release/pacer-iced
PROTO_THEME=dark …                           # the dark colours
```

Headless, as measured: `tools/session.sh` starts Xvfb, a session bus and a StatusNotifierWatcher
(`tools/sni.py watch`), and writes the environment to source. `tools/sni.py menu` prints what a
tray would show of each registered item, `tools/sni.py click Open` presses a row.

## Measuring

`tools/measure.sh NAME -- BINARY` does everything to one toolkit, against a fresh invented history
each time, with nothing else of them running; `tools/run-all.sh` does the four one after another.
For each it records, in `results.txt`:

| What | How |
| --- | --- |
| Binary | the release binary's size, stripped |
| First frame | `PROTO_T0_MS` is set just before the launch; the program says how long after it the first frame with data was drawn: after Slint's `AfterRendering`, GPUI's `on_next_frame`, iced's first `window::frames()` tick with data, the page's second `requestAnimationFrame` in Tauri. Six launches; the first, with a cold page cache, apart |
| Memory | RSS and PSS from `/proc/<pid>/smaps_rollup`, summed over the process and every descendant (WebKit's web and network processes), at 2 and 10 minutes open and idle, and 2 minutes after the window was closed (tray only) |
| CPU | utime + stime of the tree over minutes 5 to 10 open and idle, and over 5 minutes while the invented daemon is `--busy` (an answer every 2 s, a reading every 20 s), in % of one core |
| Libraries | what the running tree has mapped (`libs.txt`) |
| Tray | the watcher's registration, the menu as GetLayout returns it, then Open and Quit pressed over D-Bus |

There is no GPU on the box: Mesa's llvmpipe (OpenGL) and lavapipe (Vulkan) do the drawing on the
CPU, inside the program's own process. On a machine with a GPU, CPU and memory are both different
(usually lower CPU, and driver memory that is shared or on the card), so the numbers rank the
toolkits under software rendering, which is also what a Linux VM or a machine without working
drivers gets.

## On macOS

Only on a disposable macOS box with nobody at it (never someone's own Mac):
- `tools/mac/ui.swift` closes windows and opens menus through Accessibility;
- `tools/mac/measure-mac.sh` runs the same protocol.

Both need an ssh session that may record the screen and use Accessibility. On the boxes used here that was
the box's own sshd (`ssh localhost`), not the remote shell the box came with.

`tools/mac/run-all-mac.sh` runs the five, one after another.

- **Memory** is `phys_footprint` from `proc_pid_rusage`, as `tools/mac/macstats.py` reads it.
- **Cold launches** come after `purge`.
- **SwiftUI** is built with `swift build -c release` and measured stripped.
