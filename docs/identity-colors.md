# Identity colors

How Pacer picks the color of a project or a model: the wedges of the donuts, the legends and the
dots. It is in `PacerUI/CollectionColor.swift`, `PacerUI/ModelPalette.swift` and
`PacerUI/PacerDonut.swift`.

## Goals, and the one we gave up

A project/model color should be:

1. **Stable** — survives a clone in another folder and a leaderboard
   reshuffle. The same project is the same color tomorrow.
2. **Pretty** — vivid and cohesive, not muddy; readable on light and dark.
3. **Consistent** — one color per identity, *everywhere*: 7d or 90d,
   filtered by a collection or not, donut or dot.
4. **Distinct** — no two wedges in a donut look alike.

You can't have all four. (3) and (4) are in direct tension: guaranteeing the
*visible* slices are distinct means the color must depend on what else is
visible, which breaks "same color everywhere." **We chose 1 + 2 + 3 and gave
up a hard guarantee on 4.** See the decision below — it was deliberate;
don't silently re-add de-collision.

## Stability: from what a project is

A color is worked out from a piece of text and nothing else: for a project that text is its
repository's address, else its folder, and for a model its short name. So it is the same on every
screen and after every start, and nothing has to be stored. A project whose repository moves to
another address gets another color. 0.9 wrote the text down when it first saw a project, so some
projects have another color since 1.0.

Anybody can have another one: `project.color/<project>` in the engine's settings, and for a collection
the color somebody picked, goes before it. The app has no color picker for projects (the owner's
decision: colors that nobody has to look after).

## Prettiness — the OKLCH "pretty ridge"

`pacerGeneratedColor(seed)` hashes the seed (FNV-1a + a murmur avalanche
finalizer, so sibling paths like `…/acme/api` and `…/acme/web` scatter
across the wheel instead of clustering) into a **continuous hue**, then
reads lightness + chroma from a **ridge** sampled from Apple's macOS system
colors (`pacerColorRidge`). Pretty colors don't live on a flat plane:
measured in OKLCH, the system palette's lightness ranges 0.53–0.87 and
chroma 0.11–0.24 across the wheel — reds/blues/purples are deep and
saturated, yellow is light, teals are soft. A flat lightness/chroma washes
out the deep hues and muddies the light ones (the "mustard/olive" bug). The
ridge interpolates L+C by hue (smoothstep, wraparound) so a continuous hue
looks as good as the discrete palette it was sampled from. A hue-safe
light/deep jitter adds variety without ever darkening the yellow band into
mud.

The curated `pacerColorPalette` survives only as the **collection color
picker grid** (a manual `colorHex` override); auto colors are generated.

## The decision: pure hash, not de-collision

We shipped, then reverted, a render-time **de-collision** pass that
guaranteed distinct slices (goal 4) by nudging any too-close pair apart. It
was reverted because it computed over the *visible* set, so a project's
color changed when the time range or collection filter changed the top-N —
breaking consistency (goal 3), which matters more.

The measured trade-off, over thousands of random project sets:

| how similar (OKLab ΔE) | 5-slice donut | 8-slice donut |
|---|---|---|
| < 0.06 (nearly identical) | ~40% | ~75% |
| < 0.10 (confusingly similar) | ~72% | ~98% |
| < 0.14 (clearly close) | ~91% | 100% |

So pure hash produces a look-alike pair in **~70% of five-slice donuts** —
it's not bad luck, the pretty-color space is just too small to scatter a
handful of random points without overlap. A second value dimension barely
helped (72%→72%). We accept this: consistency and dead-simple, portable,
predictable color beat guaranteed-distinct-but-shifting.

Alternatives considered and **rejected** — don't re-propose without new
information:

- **Render-path de-collision** (what we reverted): distinct per chart, but
  a project's color depends on the visible set → shifts across range/filter.
- **Persist a distinct color per project** (assign at first-seen, store it):
  consistent, but the color then depends on *what else existed when the
  project was first scanned* — a DB rebuild in a different scan order
  recolors projects, so it's no longer a pure function of identity. Also
  capacity-bounded (~9 distinct in 1-D, ~25–30 with a value axis); nothing
  keeps 50 projects distinct.

If distinctness ever becomes a hard requirement, the least-bad option is
de-collision over the **full, stable project set** (view-independent), which
keeps consistency — but it still can't beat the capacity wall, so it wasn't
worth the complexity for the current app.
