# What drawing costs, and how it was measured

The engine counts in a process of its own, so what the app costs is drawing, waking, and what macOS
does to an app that nobody sees. This is what was measured about that, most of it on Pacer 0.8 and 0.9.
The rules that follow from it are in `AGENTS.md`, "Performance" and "What is drawn waits until someone
can see it".

## How to look

1. **`make perf-snapshot`** says what the running Pacer and its engine cost, from outside.
   `make render-live PAGES=… HOLD=60` says what one page costs while it is open, in a process of its
   own.
2. **The log.** `[MainThread] stalled Nms (cpu Nms) … · ran: …` and the `[Hang]` lines.
3. **`sample`** when those don't say enough:
   `sample $(pgrep -f '/Pacer\.app/Contents/MacOS/Pacer') 10 -file /tmp/p.txt`, then search for
   `_layoutSubtreeIfNeeded`, `cacheDisplayInRect`, `_updateReplicants` and `_scalableMinSize`: where
   AppKit spends its time when a SwiftUI view moves in the wrong place.
4. **A duration by the wall clock lies for an app in the background.** macOS slows it down, and a
   duration can be ten times its processor time with nobody waiting on it (#173). Processor time close
   to wall time means the main thread worked; far below means it waited or was held back (#168).
   `make install` builds Debug, where Swift's own code runs about 2.2 times slower than in a release.

## What looked harmless and was not

1. **`.repeatForever` in a view that `NSStatusItem` hosts.** Each frame runs the view's body, AppKit
   hears that the content changed, and `_updateReplicants` → `cacheDisplayInRect` draws the whole item
   into a bitmap, 60 times a second. Show a state, and change it once with `withAnimation`.
2. **`TimelineView(.animation)` in an `NSToolbarItem`.** Also with a fixed frame: each tick rebuilds
   the view, its size may have changed, so `NSToolbarItem _scalableMinSize` lays out the whole toolbar.
   The same happens without any animation when such a view redraws often and nothing in it changed. Put
   what it draws into a small `Equatable` value and use `.equatable()`. With that, three updates drew
   the freshness label 0 times instead of 10.
3. **`LazyVStack` of heavy chart cards in a `ScrollView`.** The stack builds a card when it comes into
   sight, so scrolling builds a whole chart in the middle of the movement. A sample taken *while
   scrolling*, the only way to see it, had the main thread 74 to 99 % idle and still lost frames: the
   cost was on the render thread. A page with a few fixed cards takes a plain `VStack`
   (`PageScaffold`'s `lazy: false`). **Scrolling that stutters with an idle main thread is the cost of
   building views.**

## While every display sleeps (#428, #505)

On one Mac's day, with the displays off for all but 1.4 hours, drawing took 634 s of the main thread's
processor time, about 28 s an hour, for nobody. With what is drawn held back by `ViewRefreshGate`, and
two smaller causes removed, it was 0.1 to 0.3 s an hour.

A time profile of the sleeping Mac said where it went: half of it was `_updateReplicants`, the menu bar
item laid out and drawn again for every menu bar after a number in its label changed. A redraw of the
label that moves a number costs about ten times what the dropdown's body does.

The second cause was settings. A write to the App Group store, whatever its key, re-ran every view with
an `@AppStorage` on that store, and the budget for telemetry wrote there every ten seconds. The label
reads `MenuBarLabelSettings` since, which changes only when one of its values does, and what nobody
shows is in `PacerPreferences.privateStore`.

## Starved while the screen is locked (#598, #616)

A Mac's log had 40 hangs of 10 s or more in four days, one of 391 s, 19 of them while "displays awake".
Not one came while anybody could see Pacer.

**What happens.** While an app has a visible window, AppKit keeps it out of App Nap. Some 40 to 60 s
after its last window is covered, which the lock screen and the screen saver do while the display is
still lit, that ends, and every thread of the process goes to priority 4 (46 for an app on screen that
is not in front, 47 for the one in front). At 4 it comes after everything else on the Mac. If the Mac
is busy, that is almost never: in 30 of the 40 hangs the main thread had less than 1 % of a core, and
it was ready to run. This is how Apple documents it ("the screen saver is on (thereby occluding all
apps' windows)").

**So nothing is drawn behind a locked screen.** `ViewRefreshGate` holds what is drawn, on
loginwindow's notice confirmed by the window server's session, and asks again at a refresh it would
hold and whenever Pacer turns visible, active or key. The refreshes ask at most once in 5 s
(`ViewRefreshGate.lockLookGap`): an engine at work offers a refresh every few seconds. One that
comes sooner is held, and the window server is asked once when the 5 s are over. The ask itself is a
round trip to the window server, and on the napped main thread it was what the locked hangs were in:
it is made on a thread of its own (`ViewRefreshGate.askingOffMain`), one at a time, and the answer
comes back to the main thread, which holds or delivers then. Opening the menu and the unlock notice
deliver at once, without asking. In the log:

```
[ViewWork] screen locked — holding view refreshes
[ViewWork] screen unlocked — delivered 5 held signal(s): … · held 12m 5s
```

and a stall in between says ` · views held (screen locked)`. `screen unlocked (window server, …)` means
that the notice never came and the check caught it.

**How to read a `[Hang]` line.** It carries readings taken at 2 s and then every 5 s:

` · nap 12/12 · main runnable 12/12 pri 4 max 4 qos user-interactive role background · visible none 12/12 · screen locked 12/12 · app regular inactive · dashboard occluded · menu closed · thermal nominal`

- `nap`: in how many readings the process was held back. `pri` and `max`: the main thread's priority
  and its ceiling. `runnable` against `waiting` tells starved from blocked; the stack on the "and
  counting" line says on what.
- `visible`: what of Pacer was on screen (`dashboard`, `menubar`, `none`), as its windows last heard.
  `?` before the app has said anything, which is a hang at the start.

| It says | It was |
| --- | --- |
| `nap N/N`, `pri 4 max 4`, `visible none` | napped behind a lock or the screen saver. Nobody saw it |
| `nap 0/N`, `pri 46` or `47`, `visible dashboard`, `screen locked 0/N` | starved in front of somebody: the Mac is full, or something else is wrong. Not seen yet |
| `waiting` in most readings | blocked, not starved |
| `nap` above 0 with `visible dashboard N/N` | macOS napped a Pacer that somebody could see. Then keeping it awake while a window is visible is worth building |

A hang that nobody could see is counted and not reported as an error (`HangReportPolicy`).

**By hand,** what macOS did: `/usr/bin/log show --start … --end … --predicate 'process ==
"runningboardd" AND eventMessage CONTAINS "com.ericandrechek.pacer" AND (eventMessage CONTAINS "AppNap"
OR eventMessage CONTAINS "FUSB")'`. The lines `Set AppNap state` are gone after some days; a nap still
shows in the adapter's assertion that shrinks to `Enable PreventTimerThrottleTier5`.
