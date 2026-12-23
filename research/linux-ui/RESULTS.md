# Results: four Rust UI toolkits, on Linux and on macOS, with SwiftUI beside them

The same small screen was built in iced, Slint, GPUI and Tauri, and on macOS in SwiftUI too. Each
was then measured the same way against the same invented history (`bin/dev-invented.py`, three
invented accounts, 45 days). What was measured and how is in [README.md](README.md). The screen:
the rate-limit pace card (three limits, each with its chart and even-pace line), the Today tile,
and a tray or menu bar item whose menu has a row for each limit, then Open and Quit.

## The short answer

- **On macOS, where every toolkit had a GPU, the four Rust ones are within a few MiB of native
  SwiftUI**, except Tauri.
  - With the window open: SwiftUI 25 MiB, GPUI 24 (it draws no text in the VM, so this is
    understated), Slint 31, iced 39, Tauri 56 over four processes.
  - With only the menu bar item: all five sit at 24–30 MiB.
  - Idle CPU is 0.01–0.04% for all five.
- **On Linux the GPU-path numbers are dominated by the emulated GPU** (no GPU on the box).
  - On their software renderers, iced and Slint take 17 and 20 MiB, with the window or with only
    the tray.
  - Tauri takes 200–330 MiB open and about 140 MiB with only the tray. WebKitGTK and GTK stay
    loaded.
- **My pick for the Linux and Windows window is Slint**, with iced second. Slint is the only
  light one with accessibility (AccessKit), it has a stable 1.x API, and it has a software
  renderer chosen at run time. Its licence needs the owner's decision (below).

## Linux

One disposable Linux VM: 8 vCPU (x86_64), 16 GiB, Ubuntu 26.04, Xvfb, a session bus, and **no
GPU**. Every GPU path ran on Mesa's software rasterisers, in the program's own process:
llvmpipe for OpenGL and lavapipe for Vulkan. That inflates memory and CPU for three of the four;
see "What the numbers cannot tell".

The runs used release builds, thin LTO and stripped binaries, with Rust 1.100.1. One program ran
at a time with nothing else running, and each run started from a fresh invented history. Memory
is PSS summed over every process of the program. CPU is a percentage of one core.

| Toolkit | Binary MB | First frame ms, warm / cold | PSS open, 2 / 10 min, MiB | Processes | PSS with only the tray, MiB | CPU idle % | CPU busy % | Lines |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| iced 0.14 (wgpu, Vulkan) | 18.2 | 108 / 1368 | 124.4 / 124.6 | 1 | 104.2 | 0.04 | 0.38 | 201 |
| Slint 1.19 (FemtoVG, OpenGL) | 21.9 | 241 / 773 | 110.6 / 110.9 | 1 | 112.2 | 0.02 | 0.18 | 231 |
| GPUI 0.3 (wgpu, Vulkan) | 30.9 | 92 / 931 | 133.8 / 133.9 | 1 | 122.4 | 0.39 | 0.50 | 186 |
| Tauri 2.13 (WebKitGTK 4.1) | 8.0 + WebKitGTK | 721 / 1988 | 330.0 / 331.5 | 3 | 143.0 | 0.12 | 0.92 | 229 |

- **First frame** is the time from the launch to the first frame drawn with data in it. "Warm"
  is the median of five or six launches. "Cold" is the median of three launches with the page
  cache dropped first (`tools/cold.sh`).
- **Busy** is the invented daemon's `--busy` mode. In a minute it announced 13 `usage` and 3
  `limits` changes, and each one makes every program fetch its whole screen again. The
  daemon's own CPU was 0.15–0.20% in every busy run.
- **Lines** counts the toolkit's own code, without blank lines or comments. All four share
  `shared/`: 416 lines of engine and screen model, plus 70 lines of StatusNotifierItem tray for
  the three without a tray of their own.

Every one of the four:
- drew the same screen in light and dark;
- registered its tray on the session bus as a StatusNotifierItem;
- answered dbusmenu with the rows ("5H 70%", "7D 62%", "FABLE 7D 55%", then Open and Quit);
- stayed running with its window closed, brought the window back from Open, and ended on Quit.

Pictures: `pictures/linux/`.

### The same programs on their software renderers

iced, Slint and WebKitGTK can each be told at run time to draw without the GPU path:
- iced: `ICED_BACKEND=tiny-skia`;
- Slint: `SLINT_BACKEND=winit-software`;
- WebKitGTK: `WEBKIT_DISABLE_COMPOSITING_MODE=1`.

These are the shorter runs (`QUICK=1`: idle 2 + 2 min, busy 2 min). They show what each toolkit
costs without the emulated GPU in its process. The pictures came out the same.

| Variant | First frame ms, warm | PSS open, MiB | PSS with only the tray, MiB | CPU idle % | CPU busy % |
| --- | ---: | ---: | ---: | ---: | ---: |
| iced, tiny-skia | 51 | 16.9 | 15.7 | 0.03 | 0.10 |
| Slint, software | ≈ 23 (timed before the frame, see below) | 20.1 | 19.6 | 0.02 | 0.05 |
| Tauri, no compositing | 169 | 202.7 | 137.2 | 0.02 | 0.43 |

GPUI has no software renderer: wgpu (Vulkan or GL) on Linux, Metal on macOS, and Direct3D 11 on
Windows.

Slint's software renderer offers no rendering notifier. Its first frame is timed from the first
turn of the event loop after the window is shown, which comes just before that frame is drawn.

### Runtime dependencies (Ubuntu packages the running program had loaded)

- **iced, GPUI**:
  - libvulkan1 (or libegl1 and libgbm1 for GL), libwayland-client0, libxkbcommon-x11-0 and the
    libxcb-* family;
  - the Mesa drivers, which any desktop has.
  - 49 and 44 packages loaded, most of them Mesa's and X's.
- **Slint**: libgl1, libfontconfig1, libfreetype6, libxkbcommon-x11-0 and X; 52 packages.
- **Tauri**:
  - libwebkit2gtk-4.1-0 (with libjavascriptcoregtk, libsoup-3.0 and the GStreamer libraries),
    libgtk-3-0, and libayatana-appindicator3-1 for the tray;
  - 133 packages loaded.
  - The 8 MB binary is small because the browser engine is the system's: a distro dependency
    that a package has to declare, and a version that differs from one distro to the next.

## macOS

A disposable macOS VM: macOS 26.6, arm64, 8 vCPU, 20 GB, Apple's
paravirtual GPU (Metal), Xcode 26.5, Swift 6.3.2, Rust 1.100.1.

The protocol was the same as on Linux (`tools/mac/measure-mac.sh`), with the same invented
daemon, release builds, one program at a time, and nobody at the machine. Memory is
`phys_footprint`, which is what Activity Monitor shows as Memory; macOS has no PSS. It is summed
over the program and, for Tauri, WebKit's GPU, Networking and WebContent processes. Cold
launches came after `purge`, which empties the file cache of the system's frameworks too.

| Toolkit | Binary MB | First frame ms, warm / cold | Memory open, 2 / 10 min, MiB | Processes | Memory with only the menu bar item, MiB | CPU idle % | CPU busy % | Lines |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| SwiftUI (Swift Charts, MenuBarExtra) | 0.2 | 370 / 3612 | 24.9 / 25.1 | 1 | 26.9 | 0.04 | 0.37 | 206 + 274 |
| iced 0.14 (wgpu, Metal) | 9.3 | 240 / 2867 | 38.5 / 38.5 | 1 | 27.3 | 0.01 | 0.11 | 201 |
| Slint 1.19 (FemtoVG, OpenGL) | 12.0 | 238 / 1301 | 30.9 / 31.6 | 1 | 30.0 | 0.03 | 0.43 | 231 |
| GPUI 0.3 (Metal), **no text drawn: understated** | 9.2 | 105 / 1229 | 23.5 / 22.8 | 1 | 23.8 | 0.01 | 0.08 | 186 |
| Tauri 2.13 (WKWebView) | 7.4 | 1572 / 5787 | 55.7 / 55.9 | 4 | 29.5 | 0.03 | 0.42 | 229 |

- **SwiftUI's lines.** 206 are its screen. The other 274 are its own port of what `shared/` does
  for the Rust ones: the socket, the routes and `/v1/changes`.
- **The menu bar item.** On every one of the five, it showed "Pacer", and its menu had the three
  rows, Open and Quit; that was read back through Accessibility. Each program also stayed
  running with its window closed, reopened from Open and ended on Quit.
- **Busy mode.** It reset the menu's rows 17–18 times in each busy run.
- **The three Rust toolkits without a tray of their own** use tray-icon here, as Tauri does
  inside.
- **GPUI drew every shape and no text in this VM.**
  - The text is laid out (the chips have their widths) but no glyph appears, with Inter and with
    Helvetica alike. GPUI keeps glyphs in an `A8Unorm` Metal atlas, and the paravirtual GPU
    seems not to sample it; Zed draws text on real Macs.
  - So its memory, first frame and CPU here lack the glyph atlas and the text drawing, and are
    lower than they would be. Its Linux row, which drew text, is the fair one.
  - GPUI has no other renderer on macOS to try.
- **Slint's reading with only the menu bar item was taken again.** In the full run, a WebKit
  process of the system's own (not Slint's) started during that phase and was counted. The
  rerun (`tools/mac/tray-only.sh`) read 30.0 MiB and 0.00% CPU. WebKit processes are now
  counted only for Tauri.
- **Slint uses OpenGL here**, which macOS has deprecated. Its Skia renderer can use Metal.
- **Tauri's window** came out 32 points short. Its ordinary title bar lies over the page (a
  full-size content view), so on macOS its window is given the title bar's height as well.
- **Cold launches.** SwiftUI's 3.6 s and iced's 2.9 s cold launches are mostly the system
  frameworks being read back in after `purge`. A Mac rarely has them all out of memory, so the
  warm column is the everyday one.

Pictures: `pictures/macos/`.

## What was hard, toolkit by toolkit

**iced 0.14** (MIT).
- **Charts.** The chart was the easiest of the four: `canvas` has paths, strokes and dash
  patterns built in.
- **Tray.** iced has none. The tray here is ksni on Linux and tray-icon on macOS, fed through a
  subscription stream.
- **Window lifecycle.** `iced::daemon` keeps the program alive with no window, which a
  tray-first app needs.
- **Timing the first frame.** Subscribing to `window::frames()` keeps iced redrawing for as long
  as the subscription lives, so the prototype drops it after the first frame.
- **Accessibility.** There is none: iced 0.14 has no AccessKit, and a screen reader sees
  nothing. That is the biggest gap for a public app.
- **Text.** cosmic-text renders well and falls back to other fonts.
- **Renderer.** wgpu covers Vulkan, Metal, DX12 and GL, with a tiny-skia CPU fallback chosen at
  run time.
- **Windows.** It cross-built for Windows (x86_64-pc-windows-gnu) unchanged.
- **Maturity.** 0.x, with breaking changes in every release, about once a year. 0.14 is from
  December 2025, and the repository is active.

**Slint 1.19** (GPL-3.0, or its royalty-free licence, or a paid one).
- **Charts.** `Path` takes SVG commands but keeps a square aspect unless told `fit: fill`. It
  has no dash pattern, so the even line is generated as 40 short segments in Rust.
- **The `.slint` language.** The UI lives in its own `.slint` language, compiled by `build.rs`.
  Typed properties and callbacks make the Rust side small, and there is a live preview and a
  language server.
- **Tray.** Slint has none: ksni and tray-icon again.
- **Closing to the tray.** `on_close_requested` plus re-creating the window on Open. The window
  is dropped on close, but with the GL renderer the memory stays: 112 MiB with only the tray
  on Linux, against 20 MiB on the software renderer.
- **Accessibility.** AccessKit through winit. The Windows build imports UI Automation.
- **Renderer.** FemtoVG (GL) by default, with Skia and a software renderer as alternatives,
  chosen at run time.
- **Windows.** It cross-built for Windows unchanged.
- **Licence.** Pacer is MIT, so Slint would come under its royalty-free desktop licence. That
  licence asks for visible attribution, such as an "About Slint" item or a "Made with Slint"
  badge. That is the owner's call, not a technical one.
- **Maturity.** A stable 1.x API, releases about monthly, and a company behind it.

**GPUI 0.3** (Apache-2.0).
- **Rust version.** It needs the newest stable Rust: it would not build on 1.98, because the
  `drop_guard` feature was not yet stable there.
- **Defaults off macOS.**
  - It quits when the last window closes, so the prototype sets `QuitMode::Explicit` to keep the
    tray.
  - Its default line height is the golden ratio, which cut off the Today tile until the
    prototype set 1.25.
- **Charts.** `canvas` with a path builder and dash arrays: easy.
- **Tray.** GPUI has none.
- **First frame.** The fastest: 92 ms warm on Linux.
- **Idle CPU.** Ten times the others with the window open (0.39%). One of its threads wakes about
  133 times a second while nothing changes: its frame clock, which stops once the window closes
  (0.02% with only the tray).
- **Binary.** The largest, at 31 MB.
- **Accessibility.** AccessKit arrived in 0.3. It is new.
- **Windows.** A release build compiles its Direct3D shaders with `fxc.exe`, which only runs on
  Windows. The cross-build from Linux failed for that reason; the debug build compiled. A
  Windows CI runner would build it.
- **macOS VM.** It drew every shape but no text: see the macOS section.
- **Maturity.** Its API follows what Zed needs. The crates.io releases are recent (0.3 in
  December 2026), its documentation is thin, and `gpui-component` is the widget library around
  it.

**Tauri 2.13** (MIT or Apache-2.0).
- **Charts and text.** A chart is a few lines of SVG, and any web chart library would do. Text
  and layout are a browser's.
- **Tray.** The only one of the four with a tray built in. On Linux it is
  libayatana-appindicator over GTK, which warns that it is deprecated.
- **CSP.** Tauri adds a nonce to the content security policy, which silently disables inline
  `style=` attributes, so colours are set through the CSSOM.
- **Accessibility.** The web view's: AT-SPI through WebKitGTK, the platform's on macOS and
  Windows.
- **Cost.**
  - The heaviest by far on Linux: 330 MiB PSS over three processes with the window open, 143 MiB
    with only the tray. With the window closed the web process ends, but the network process
    and GTK stay.
  - The slowest first frame.
- **Windows.**
  - The cross-build needed `icons/icon.ico`, which `tauri-build` requires for the Windows
    resource file.
  - It needs the WebView2 runtime, which Windows 11 ships with. With the GNU toolchain,
    `WebView2Loader.dll` must ship beside the exe.
- **Maturity.** Stable 2.x, a large community, and frequent releases.

## Which I would pick

**Slint, on its software renderer or Skia, with ksni for the Linux tray and tray-icon for
Windows.** The reasons:

- **Cost.**
  - It costs about what native SwiftUI costs on macOS: 31 MiB open and 30 MiB with only the menu
    bar item, against SwiftUI's 25 and 27.
  - On Linux its software renderer is 20 MiB, with the window or with only the tray, at 0.02%
    idle CPU.
  - Choosing the renderer at run time also means a machine with a broken GL driver still gets a
    window.
- **Accessibility.** It is the only light toolkit here with AccessKit (UI Automation on Windows,
  AT-SPI on Linux). A public app that a screen reader cannot read is a gap that is hard to close
  later.
- **Stability.** A stable 1.x API, monthly releases and a company behind it; iced and GPUI are
  0.x.
- **Charts.** The pace chart is a `Path` with SVG commands. The one awkward part, no dash
  pattern, is a few lines of Rust.

**The catch is the licence, and it is the owner's call.** Pacer is MIT. Slint is GPL-3.0, or a
royalty-free desktop licence that asks for visible attribution (an "About Slint" item or a "Made
with Slint" badge), or paid.

**If that is unacceptable, iced is the second choice.**
- It is MIT, as light as Slint on its tiny-skia renderer (17 MiB), and has the nicest canvas.
- But it has no accessibility at all today, and its API changes with every release.

**Not GPUI, for now.**
- It had the fastest first frames and was light on macOS.
- But it wakes about 130 times a second with a window open on Linux.
- A release build for Windows has to be made on Windows.
- It has no software renderer, it needs the newest Rust, and its API is shaped by Zed.
- Worth another look in a year.

**Not Tauri for a window that is mostly closed.**
- It is the easiest to build in, has the best text and accessibility, and the only built-in tray.
- But on Linux it keeps GTK and WebKitGTK loaded: about 140 MiB with only the tray, against
  20–30 MiB for the others.
- Its first frame is the slowest everywhere: 0.7 s on Linux, 1.6 s on macOS warm.
- It needs WebKitGTK 4.1 from the distro, and WebView2 on Windows.

## What the numbers cannot tell

- **Linux had no GPU.**
  - Every GPU path ran on llvmpipe or lavapipe inside the program's process. That alone is
    about 90–100 MiB of each Linux PSS figure for iced, Slint and GPUI (compare the
    software-renderer table), and their CPU includes rasterising on the CPU.
  - On a desktop with a GPU, the driver's own footprint takes its place instead, and that
    differs by vendor. Mesa's hardware drivers also map large libraries, LLVM among them for
    AMD.
  - The ranking by memory on a real desktop is better read from the software-renderer table and
    from macOS than from the GPU-path rows.
- **The macOS box is a VM with a paravirtual GPU.** Metal works, but its memory and timing are
  not a Mac's. GPUI drew no text there, which a real Mac does not show.
- **First frames read the realtime clock**, which the Linux VM's time sync can set back between
  the launcher's reading and the program's. A few launches read 0 ms and are left out, and the
  others may be off by tens of milliseconds.
- **Interaction is not measured.** Nothing here measures input latency, resizing, scrolling,
  HiDPI, or how each toolkit behaves on Wayland compositors and GNOME without the AppIndicator
  extension. GNOME hides StatusNotifierItem trays unless the extension is installed.
- **None ran on Windows.** The Windows column is whether the program builds, not whether it
  runs. The tray on Windows would be tray-icon for all four, and it is not wired here.
- **One screen.** A bigger app changes the picture for the toolkits with fixed costs (WebKit,
  the GPU context) less than for the ones whose costs grow with the UI.
