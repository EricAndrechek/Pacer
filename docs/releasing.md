# Releasing Pacer

This doc covers cutting a release and the one-time setup behind it.
The release pipeline lives in
[`.github/workflows/release.yml`](../.github/workflows/release.yml) —
tag-driven, GitHub-Actions-hosted, no local steps once the secrets are
in place.

## The fast path: `bin/ship.sh`

Most of a release is plumbing you shouldn't babysit. [`bin/ship.sh`](../bin/ship.sh)
does the mechanical parts and exits non-zero the moment something's off:

```sh
bin/ship.sh preflight            # on main? clean? synced? feed live? → suggested next version
bin/ship.sh notes <version>      # preview the exact notes CI will publish
bin/ship.sh release <version>    # tag → watch the Release run → verify (backgroundable)
bin/ship.sh verify <version>     # health-check a published release any time
bin/ship.sh feeds                # is the update feed live where a release will write it?
```

`preflight`, and `release` again just before it tags, fail unless the update
feed is where the release will write it and live: the app's `SUFeedURL` is
`https://pacer.andrechek.com/appcast.xml`, the site serves main's
`site/public/appcast.xml` and `price-history.json` byte for byte, the newest
Workers Builds check on `main`'s site commit succeeded (a failed site build
leaves the old deployment serving, and would also swallow the release's feed
commit), and, while the [legacy mirror](#the-legacy-github-pages-mirror) is
on, gh-pages holds the same bytes (for `price-history.json`, the same curated
prices: [the price list](#the-price-list) moves on between releases).
`SHIP_SKIP_SITE_BUILD_CHECK=1` skips only
the Workers Builds check, loudly, for the case where Cloudflare reports no
check runs at all.

`release` blocks until the workflow finishes and then runs `verify`, which
checks the whole chain end to end: the GitHub Release has the DMG asset; the
site's appcast (`https://pacer.andrechek.com/appcast.xml`, what 0.9.4 and later
read) advertises the version, waiting up to 15 minutes for Workers Builds to
deploy it; while the mirror is on, the GitHub Pages copy (what 0.9.3 and
earlier read) is byte-identical to it, and `price-history.json` has the same
curated prices (byte-identical unless the price list moved on meanwhile); the
price history served decodes and is no older than the release's; the item's
`<enclosure>` length matches the published asset, and — if `uv` is available —
the DMG's EdDSA signature validates against the app's embedded
`SUPublicEDKey`. For every delta update the item advertises, it checks the
delta is a release asset of its stated length and that its signature
validates too. Run `release` / `wait-ci` backgrounded so nothing has to poll
them.

`release` ends by installing on the owner's Mac: it fast-forwards the main
checkout (which must be clean, else it says so and skips; nothing is stashed)
and runs `make install` there, so the Mac always runs either the release or
the next candidate, whose soak starts at once. If main has no app-code change
since the tag, the build is release-equivalent and `bin/build-git-info.sh`
labels it as the tag ("0.9.13 · dev (sha)", not "0.9.13+3"); the app-code
paths are defined once in `bin/app-code-paths.sh`. Labels never guess the
next version. Skipped with `SHIP_NO_INSTALL=1` or while another
`dev-install.sh` runs; `SHIP_DRY_RUN=1` prints which case applies without
installing.

> **Agent note.** A Claude Code skill, [`/ship`](../.claude/skills/ship/SKILL.md),
> wraps this with the project's release *protocol*: work on branches, install
> locally first, then a **single** approval gate (version bump + notes) before
> anything is pushed/merged/tagged; after approval it lands the PR, converges
> branches, and runs `bin/ship.sh release` autonomously. It never drives your
> GUI to confirm the Sparkle update — the headless signature check stands in.

## Cutting a release (steady state, under the hood)

The steps `bin/ship.sh` automates, spelled out:

1. Land your changes on `main`. `CI` (PacerCore tests + verify build)
   should be green.
1b. If any UI changed this cycle, regenerate the README screenshots so the
   published assets match the shipping version: run the README screenshots
   workflow — it runs when a PR is marked ready, or by hand with
   `gh workflow run screenshots.yml --ref <branch>` — and land its commit. See
   [`docs/screenshots.md`](screenshots.md).
2. Decide the version number. The release-notes PR that adds
   `docs/release-notes/<version>.md` also sets `version` in
   `core/plugins/claude-agents/.claude-plugin/plugin.json` to it: who has the
   Claude Code plugin from this repository (`pacer@pacer`) gets a new copy only
   when that string changes
   ([plugins/host-marketplace.md](https://code.claude.com/docs/en/plugins/host-marketplace.md),
   "Release a new version"), and `AgentsPluginTests` fails until the two
   agree. Who has it from `pacer setup` gets the copy that `pacerd` carries,
   whatever the version says. Versions are `<major>.<minor>.<patch>`,
   semver-ish. A new version of the store bumps the minor; bug fixes /
   additive UX bump the patch. Nothing resets the store: the engine migrates it in place,
   from whatever release the Mac had (`SCHEMA` in
   `core/crates/store-sqlite/src/file.rs`; `bin/ship.sh` says when it differs
   from the last release's).
   Write the notes and the `plugin.json` bump INTO the release candidate,
   before its install: `plugin.json` is app code, so a bump committed after
   the soak makes `bin/ship.sh soak` refuse `main` (it did on 0.9.15).
3. Tag and push:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

4. Watch the `Release` workflow. It will:
   - Build a Release-config app.
   - Sign with Developer ID, embed the Hardened Runtime entitlements.
   - Package as a styled DMG with a drag-to-Applications affordance.
   - Sign the DMG, notarize it (one submission; Apple tickets the app inside
     too) and staple it, then check the app inside assesses as notarized.
   - Sign the Sparkle update with the EdDSA private key.
   - Build a delta update from each of the last five releases, prove each
     one rebuilds the new app exactly, and sign the ones that pass
     ([Delta updates](#delta-updates) below).
   - Publish the DMG and the deltas as assets on a GitHub Release named `vX.Y.Z`.
   - Publish the update feed ([The update feed](#the-update-feed) below): add
     the new item, with the deltas in its `<sparkle:deltas>`, to
     `site/public/appcast.xml` on `main`, with the release's
     `price-history.json` beside it; Cloudflare Workers Builds deploys that to
     `https://pacer.andrechek.com/`. The same two files go, byte for byte, to
     the root of `gh-pages`, the legacy mirror older Pacers read.

   The Homebrew cask (`brew install --cask ericandrechek/tap/pacer`) is not
   touched by this workflow, and Pacer holds no key to the tap.
   [EricAndrechek/homebrew-tap](https://github.com/EricAndrechek/homebrew-tap)
   pins new releases itself: its `autobump` workflow finds the version with
   the cask's `livecheck`, and pins it only once the DMG proves to be signed
   by team `YZXWMJ5VBY`, notarized and stapled, and newer than the current
   pin. It runs every six hours, and the `Homebrew tap` workflow here asks it
   to run as soon as `Release` succeeds for a tag (using
   `HOMEBREW_TAP_TRIGGER_TOKEN`, which can only start the tap's workflows).
   The tap changes only the version and the checksum, so a release that moves
   something the cask names needs a PR to the tap with it. 1.0.0 does not: its
   command is `Contents/MacOS/pacerd`, and the path that 0.9 had it at and the
   cask names still leads there ([The command's old path](#the-commands-old-path)).
   `bin/ship.sh verify` waits up to ten minutes for the cask to follow and
   warns if it doesn't. To nudge it by hand:
   `gh workflow run autobump.yml -R EricAndrechek/homebrew-tap -f cask=pacer`.

5. Within ~24h, every installed Pacer instance will see the new
   release on its next launch (or on-demand via Pacer → "Check for
   Updates…"). Sparkle handles the download / replace / relaunch.

### The command's old path

Up to 0.9 the `pacer` command was an app of its own inside Pacer, at
`Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer`. The Homebrew cask links
that path into `/opt/homebrew/bin`, and Sparkle replaces the app without
Homebrew knowing (`auto_updates true`), so a new bundle without the path would
take `pacer` out of the terminals and scripts of everybody who has the cask.
From 1.0.0 on the path is two links, made in every build by
`bin/old-command-path.sh` and checked by `bin/sign-app.sh` in every app that is
signed:

```
Contents/Helpers/PacerCLI.app                  -> ../Resources/command
Contents/Resources/command/Contents/MacOS/pacer -> ../../../../MacOS/pacerd
```

- Not one link inside a real `PacerCLI.app`: codesign takes a folder of that name
  for an app and refuses to sign Pacer ("bundle format unrecognized").
- Links that stay inside the app are sealed by its signature. `codesign --verify
  --deep --strict` passes, and Sparkle's deltas from a 0.9 bundle, where
  `PacerCLI.app` is a folder, rebuild the new app exactly.
- A link of Homebrew's that leads nowhere, as after Pacer.app was moved, is
  pointed at the app at its next launch (`CommandLink.mendHomebrews`).

**What to do at the 1.0 release: nothing in the tap.** The cask installs 1.0.0 as
it is. Once no cask will be pinned back to 0.9 any more ([Pulling a bad
release](#pulling-a-bad-release)), a PR to the tap can name the program itself:

```ruby
binary "#{appdir}/Pacer.app/Contents/MacOS/pacerd", target: "pacer"
```

The old path stays in the app after that too: Homebrew makes the link anew only
when it installs or upgrades the cask itself.

## The update feed

Every installed Pacer finds its updates in one file, and only an update can
change which file that is. A Pacer pointed at a feed that stops getting
releases is stranded for good. So the feed has exactly one source of truth,
and the release that writes it also checks it is being served.

| | Site copy (primary) | Legacy mirror |
| --- | --- | --- |
| Source | `site/public/appcast.xml`, `site/public/price-history.json` on `main` | `appcast.xml`, `price-history.json` at the root of `gh-pages` |
| Served at | `https://pacer.andrechek.com/appcast.xml` (static files of the Cloudflare site; their requests run the Worker, which counts them and returns the file untouched; past the Workers Free plan's daily request limit they answer 429 until 00:00 UTC, when 0.9.5+ reads `main` on raw.githubusercontent.com and 0.9.4 waits; `site/README.md`, "The Worker") | `https://ericandrechek.github.io/Pacer/appcast.xml` (GitHub Pages) |
| Read by | Pacer 0.9.4 and later (`SUFeedURL`; the prices, since the engine, `core/crates/pacer/src/prices.rs`) | Pacer 0.9.3 and earlier |
| Written by | the release workflow, reviewed hand edits, and (the price history's `catalog` section only) the [price-catalog-sync workflow](#the-price-list) | a copy of the site copy, never edited on its own |

### Who gets updates

Only a Pacer signed by team `YZXWMJ5VBY` starts Sparkle
(`UpdateEligibility.releaseTeam`, read from the running app's own signature at
launch). A build made from source and signed by another team or ad hoc never
reads the feed, and shows "Updates are off in builds made from source" where
"Check for Updates…" would be. A signature that cannot be read, or is not there,
leaves updates on: that is also what a damaged executable looks like, and a fault
on a Mac must not strand a release.

Moving releases to another team means changing `releaseTeam` in the first release
the new team signs: with the old team still in it, that release would never
update again. `SparkleConfigTests` fails if it differs from the team
`bin/ship.sh verify` checks a release against.

### The fallback source

If the site cannot be read, Pacer 0.9.5 and later read
`https://raw.githubusercontent.com/EricAndrechek/Pacer/main/site/public/appcast.xml`
and `.../price-history.json`: the files the site deploys from, so byte-identical
once deployed, and nothing extra to publish. Not the `gh-pages` mirror, which is
frozen. The appcast moves to it for one check after a failed one (EdDSA signatures,
not hosts, are trusted); `X-Pacer-*` headers never go there; each failure is a
Sentry problem at most once a day (`docs/telemetry-plan.md`, "Feed fallbacks").
Never rename or move those paths on `main` without a migration plan.

Two more things keep Macs current (`UpdateRetryPolicy`, `App/Update/PacerUpdater.swift`):
a failed update download (`updater(_:failedToDownloadUpdate:error:)`) schedules a
background re-check after 30 minutes, then 2 hours, then leaves it to the 6-hour
interval (reset when an update gets to install), and reports "update download
failed" (`feed=update_archive`, same once-a-day limit); and a launch whose
`CFBundleVersion` differs from the previous launch's (Pacer just updated) runs
`checkForUpdatesInBackground()` once, two minutes later, so a Mac that installed an
older held update finds the newest quickly.

**Downloads wait for the install moment (after 0.9.5, #470).** A background check
that finds an update does not download it: `updater(_:shouldProceedWithUpdate:updateCheck:)`
vetoes it (`UpdateDeferral`) and the update is *available*, its first sighting kept
across launches. Checks go on every six hours meanwhile, and a newer release
replaces the pending one. When `UpdateInstallPolicy` says install, or someone
clicks "Restart to Update" / "Update to … — Restart" (shown for an available
update too), Pacer runs the check that downloads (`UpdateInstallScheduler`
arms): Sparkle reads the feed then, takes the newest release and its delta, and
the install follows at once. So a Mac several releases behind installs the newest
once, not a held older one and then the newest. What is not deferred: the user's
"Check for Updates…", critical, information-only and major-upgrade items, any
update when automatic downloads are off, and any update pending for 72 h, which
is downloaded the way it was before (the hold, then install-on-quit) so a bug in
arming cannot strand a Mac; `update.defer_fallback` counts those. An update that
is only available is not installed when Pacer quits: nothing is downloaded yet.
An arm that fails leaves the update pending. One that could not reach the site
is retried a quarter of an hour later by the feed fallback's re-check, which
downloads from the fallback feed (a plain check there would only defer the
update again); one that failed past the feed (the download, its signature or
extraction, or an authorization Sparkle asked for) is retried after 30 minutes,
then 2 hours, then every 6 hours, since each may have cost a full download. The
app menu keeps "Check for Updates…" under the update item, and a click on the
update with automatic downloads turned off runs Sparkle's own dialog. Every Sparkle behaviour this relies on is
pinned with its 2.11.0 file and line in `UpdateDeferral`; a Sparkle bump re-reads
them, and the end-to-end test below runs it.

### How a release publishes it

The `Publish the update feed` step runs `bin/publish-feeds.sh release`
([`bin/publish-feeds.sh`](../bin/publish-feeds.sh)):

1. a worktree of `origin/main`; the release's item goes into
   `site/public/appcast.xml` ([`bin/appcast-add-item.py`](../bin/appcast-add-item.py),
   which checks the whole feed still parses with the item intact), and the
   tag's `price-history.json` replaces the one beside it (the site's is kept
   only when it is strictly newer by `asOf`, or the tag's would not decode),
   keeping the site's [price list](#the-price-list): the tag's curated records
   with the site's `catalog` section (`bin/price-catalog-sync.py graft`);
2. the site's own deploy check (`site/scripts/check-feeds.mjs`) runs on the
   result, so a copy Workers Builds would refuse never reaches `main`;
3. the commit `site: publish appcast and price history for X.Y.Z` is pushed to
   `main` as `github-actions[bot]`. If `main` moved meanwhile, the push is
   redone on the new `main` (fetch, regenerate from its copy, commit, push), up
   to five times. Workers Builds builds `main` (its watch paths include
   `site/*`), runs `pnpm build:ci`, and deploys in a minute or three. The
   commit must never carry `[skip ci]`: Workers Builds honours it;
4. while the mirror is on, the same two files are copied to `gh-pages` and
   pushed as `appcast: X.Y.Z`, after the site's check and an XML/JSON parse
   pass on them. If the site's check refused the copy in step 2, the mirror
   gets nothing either: it fails closed;
5. the step fails, after trying both, unless both copies were published and
   are byte-identical. The job summary has a table saying which is where;
6. the next step, `Wait for the site to serve the new feed`, polls
   `https://pacer.andrechek.com/appcast.xml` (with a cache-busting query) until
   it advertises the version, and fails the run with an annotation saying what
   to check after 15 minutes. A green run means 0.9.4+ Macs can see the
   release.

A re-run for a release already in the feed adds nothing. A manual
(`workflow_dispatch`) run never publishes: it previews the item against
`main`'s copy and runs the same script with `--no-push`, requiring the two
copies it would push to be identical. `bin/publish-feeds.sh self-test` (in
CI) runs the whole path against a throwaway local remote.

**The mirror follows main.** `.github/workflows/feeds-mirror.yml` runs
`bin/publish-feeds.sh mirror` on every push to `main` that touches
`site/public/appcast.xml` or `price-history.json` (and by hand), so a PR that
edits either reaches 0.9.3-and-earlier Macs through `gh-pages` without waiting
for a release. It waits up to about 20 minutes for the site to serve the new
bytes (`mirror` refuses before that), does nothing when `status` already says
the copies match, and fails if they still differ afterwards. The release and
the price catalog sync mirror too; a second mirror of identical bytes is a
no-op, and their own pushes start no workflow. The release's feed check stays
as the backstop.

**The deploy gate.** `pnpm build` ends with `scripts/check-feeds.mjs`, which
fails the build, so Workers Builds keeps the deployment that is live, when
either file is missing, differs from `site/public/`, or is not fit to serve: an
appcast that is not well-formed (a stray `<`, a bare `&`, an attribute given
twice, unclosed tags), not an `<rss>`, or has an item without a build, a
version, a DMG on Pacer's releases, a length and an EdDSA signature (deltas
likewise), or a price history the app would not decode. A broken copy on
`main` therefore means *no new deploy*, never a broken feed, and `verify`
reports it as the feed not advertising the release. It also blocks every later
deploy, the next release's feed included, until it is fixed; `bin/ship.sh
preflight` fails while the site does not serve `main`'s copy, so a release is
never tagged into that state.

### The price list

Since #469 the catalog prices are merged once, on our side, instead of on
every Mac. `.github/workflows/price-catalog-sync.yml` runs
[`bin/price-catalog-sync.py`](../bin/price-catalog-sync.py) every six hours: it
fetches LiteLLM, models.dev and Catwalk, merges them exactly as the app does
(`PricingCatalogParityTests` runs the script against the app's own merge), and
folds the result into `site/public/price-history.json` as dated records in a
`catalog` section beside the curated `records`. A record is opened only when a
price changes, dated by the run that saw it, so every Mac prices the change
from the same instant; the record it replaces is closed at that instant. A
model that leaves every catalog keeps its last record open. The curated
records and `asOf` are never touched (the app reads `asOf` as every curated
row's review date), and which record prices a request stays the app's rule
(`PriceLedger.precedence`: curated beats catalog, except a catalog change
after the curated review; the list beats prices a Mac dated itself).

- **What it commits.** When the file changed, one commit to `main` as
  `github-actions[bot]`, titled `Prices: catalog price list: <models> (N
  opened, M closed)`, with every change in the body; at least weekly a
  heartbeat (`catalog.checkedAt`) so a quiet week and a stopped job look
  different. Workers Builds deploys it; app CI ignores `site/**`. Every change
  is a reviewable commit.
- **When it refuses.** A catalog that cannot be read or yields far fewer
  models than usual, a run that would close more than a quarter of the open
  prices, a rate that moves tenfold, or a model listed for the first time with
  no input or output cost: the run fails and writes nothing. It then opens,
  or comments on, one `area:pricing` issue titled "Price catalog sync is
  failing" (once per distinct reason; the next good run closes it), and GitHub
  emails whoever last changed the workflow's `schedule`. A refusal can be a
  real change (a family-wide price cut closes many records at once): check the
  catalogs, then accept it with `gh workflow run price-catalog-sync.yml -f
  dry_run=false -f accept_mass_change=true`.
- **Correcting a wrong list price.** Never `git revert` a bot commit. A Mac
  takes a new copy only when its `catalog.checkedAt` is at least as new as the
  one it cached, and a revert brings back an older one: Macs that took the bad
  copy keep it. Also, the next run would open the bad price again if the
  catalogs still say it. Instead:
  1. Fix the cause: the job's input handling, if the catalogs are right and
     the merge read them wrong (the next run then closes the bad record and
     opens the right one), or wait for the catalog to be fixed upstream.
  2. Re-price the bad window with a curated record in
     `research/price-history/curated.json` (and the site
     copy, to reach Macs before the next release): a closed record for the
     window, or an open one whose `reviewedAt` is after the bad record's
     start. Either beats the list record there (`PriceLedger.precedence`).
  3. Bump the list so every Mac takes the copy:
     `gh workflow run price-catalog-sync.yml -f dry_run=false -f heartbeat=true`
     (a run that changed something has a fresh `checkedAt` already).
     `PriceListTests` covers a Mac that cached the bad copy taking the fix.
- **By hand.** `gh workflow run price-catalog-sync.yml` is a dry run (its
  summary lists what would open and close); `-f dry_run=false` on `main`
  commits. Off `main`, and on a pull request that touches the job, it is always
  a dry run. Locally: `uv run bin/price-catalog-sync.py sync --dry-run`, and
  `uv run bin/price-catalog-sync-test.py`.
- **If it stops.** Macs keep the list they have. Once it has gone ten days
  without a `checkedAt` (`PriceSources.listStaleAfter`), the app fetches the
  catalogs itself again, daily, and its list records stop at that last check
  (`CuratedPriceHistory.forLedger`): moments up to it keep the list's prices,
  and what follows is priced by the catalogs this Mac fetched, dated by this
  Mac, as before #469. When the job is back, the list covers the gap again and
  every Mac prices it alike. A model in use that the list does not price is
  fetched directly at any time. GitHub disables schedules in a public
  repository after 60 days without activity; the heartbeat commit counts as
  activity.
- **Releases** carry the list over (step 1 above), and the legacy mirror gets
  the merged file. Between releases the mirror keeps the last release's list;
  its readers (0.9.3 and earlier) ignore the section, so `bin/publish-feeds.sh
  status` and `bin/ship.sh verify` compare its price history by the curated
  part. `bin/ship.sh preflight` warns (it never blocks) when the release moves
  a curated record's review date past a list record with a different price:
  the curated price would then win over that record, history included. Pin
  `reviewedAt` on the row to keep the list's price.

### When the site's feed did not update

`verify` says `https://pacer.andrechek.com/appcast.xml does not advertise
X.Y.Z`. Macs on 0.9.4 and later do not see the release until it does; the
mirror still serves 0.9.3 and earlier.

1. Find the build of the release commit (`site: publish appcast … X.Y.Z`) in
   Cloudflare: Workers & Pages → pacer → Deployments (and its build log).
2. A failed build: read its log. A failed `check-feeds` names the file and the
   problem; a test or a flaky install is fixed or retried in the dashboard
   ("Retry build"). Fix forward on `main` (a PR touching `site/` deploys on
   merge); never hand-edit the live Worker.
3. No build at all: check the Workers Builds connection and its watch paths
   (`site/*`, `docs/release-notes/*`, `docs/screenshots/*`), then retry the
   latest `main` build from the dashboard, or start one by hand:
   `cf builds create pacer --branch main`.
4. Then `bin/ship.sh verify X.Y.Z` again.

If the publish step itself failed, its log and job summary say which copy
did not publish:

- **`the site copy on main was NOT published`, mirror published:** the mirror
  is main's copy plus the new item, so put it on `main`: in a worktree of
  `origin/main` ([Editing the feed by hand](#editing-the-feed-by-hand)),
  `git show origin/gh-pages:appcast.xml > site/public/appcast.xml` and the
  same for `price-history.json`, check `git diff` adds only the new `<item>`,
  commit, push.
- **mirror not published, site published:** `bin/publish-feeds.sh mirror`.
- **neither:** re-run the Release workflow's failed job. Do this only then: a
  re-run rebuilds and re-uploads the DMG with a new build number, which is
  harmless only while no feed names the first one. The script adds an item
  once per version and build.

### Editing the feed by hand

Pulling a release and dropping deltas are the only hand edits. Make them on
`main`'s copy, then copy it to the mirror, and do neither while a Release run
is in progress (`gh run list --workflow=Release --limit 1`):

```sh
git fetch origin main
W="$(mktemp -d)/site"
git worktree add --detach "$W" origin/main
# edit "$W/site/public/appcast.xml" (or run bin/appcast-drop-deltas.sh on it)
git -C "$W" diff                                         # review
git -C "$W" commit -am "site: <what and why>"
git -C "$W" push origin HEAD:main                        # the publish; needs the owner's go
git worktree remove "$W"
bin/publish-feeds.sh mirror                              # gh-pages becomes the same bytes
bin/publish-feeds.sh status                              # "byte-identical" for both files
```

Workers Builds deploys the `main` commit; check it with `curl -fsSL
https://pacer.andrechek.com/appcast.xml` (served within a minute of the
deploy; clients may cache it for a minute, `max-age=60`). `mirror` refuses to
run until the site serves `main`'s copies byte for byte, so run it once the
deploy is done; it also refuses a copy that fails the site's check or does
not parse.

### The legacy GitHub Pages mirror

Pacer 0.9.3 and earlier read only `https://ericandrechek.github.io/Pacer/appcast.xml`,
so every release also writes the same bytes there, behind the repository
variable `PACER_LEGACY_PAGES_MIRROR` (on by default; `off`, `false` or `0`, any
case, turns it off):

```sh
gh variable set PACER_LEGACY_PAGES_MIRROR --body off -R EricAndrechek/Pacer   # off: gh-pages frozen
gh variable delete PACER_LEGACY_PAGES_MIRROR -R EricAndrechek/Pacer           # back on
```

A Mac on 0.9.3 updates from the mirror to the newest release there, which reads
the site's feed from then on, so any mirrored release from 0.9.4 on moves a Mac
over for good. Only a copy that passed the site's own check is ever mirrored
(`bin/publish-feeds.sh`: a release fails closed, and `mirror` also waits until
the site serves the copy).

**Retiring it: turn it off and freeze gh-pages. Never delete it.** No count can
prove that no Pacer below 0.9.4 is left: PostHog only hears from Macs that keep
usage data on, and a Mac that is rarely switched on still has to come back for
its update. A frozen mirror costs nothing and keeps moving every straggler
over; a deleted one strands them for good.

1. Wait until the 0.9.3-and-earlier share of PostHog's daily check-ins is
   negligible, over several weeks, and the mirror's newest item is a release
   from 0.9.4 on that is not pulled (so a straggler lands on a build that reads
   the site).
2. Turn the mirror off (`PACER_LEGACY_PAGES_MIRROR=off`). gh-pages stays frozen
   at the last release it mirrored, permanently, and GitHub Pages stays on.
3. Leave the mirror code in place: `bin/publish-feeds.sh mirror` is still how a
   pulled release comes out of the frozen copy (below).

A pulled release has to come out of the mirror too (`bin/publish-feeds.sh
mirror` after the edit on `main` has deployed), even when it is off: run that
once with `PACER_LEGACY_PAGES_MIRROR=on` set in the shell, or the frozen mirror
keeps offering what was pulled. Check its newest item is still a release from
0.9.4 on afterwards.

## Delta updates

A full update is the whole DMG. A Sparkle *delta* is a binary patch from one
release's app to the next: 0.8.2 → 0.8.3 is 6.5 MB. Sparkle picks the delta
whose `sparkle:deltaFrom` is the build the Mac has installed, and anyone it
doesn't fit (an older version, a modified app) gets the full DMG as before.

### How a release builds them

The `Build Sparkle delta updates` step runs
[`bin/sparkle-deltas.sh`](../bin/sparkle-deltas.sh) after the DMG is notarized.
For each of the last five published releases it:

1. downloads that release's DMG and copies its app out (read-only mount);
2. runs `BinaryDelta create` old → new, in the delta format the *old* app's
   Sparkle can apply (it is the old app's Sparkle that applies it);
3. **proves it:** `BinaryDelta apply` to a fresh copy of the old app (the same
   `applyBinaryDelta()` the installer runs: `Autoupdate/SUBinaryDeltaApply.m`),
   then requires the result to match the new app file for file (path, type,
   permissions, sha256, symlink targets, extended attributes), to pass
   `codesign --verify --deep --strict` with the team's signature, and to
   assess as notarized;
4. only then signs it with the EdDSA key and checks the signature against
   the `SUPublicEDKey` inside the *old* app, the key its Sparkle will check
   it with.

A delta that fails any step is left out with the reason in the log and the
job summary; the release still ships, with the full DMG for everyone. Passing
deltas are uploaded with the DMG, and the appcast step
([`bin/appcast-add-item.py`](../bin/appcast-add-item.py)) only names a delta
that is an asset of the release at exactly its stated length. If the item
with deltas would not validate, it writes the item without them.

Why our own check when BinaryDelta checks too: its format 4 tree hash is a
CRC32, and Sparkle has no fallback for one case (below), so nothing is
published that we have not applied and validated ourselves.

### What a client does when a delta goes wrong

From Sparkle's source (2.10.1, which 0.8.1 to 0.9.21 ship, and 2.11.0, which
changed none of it):

- **Delta download fails** (missing asset, network): falls back to the full
  DMG. `SPUCoreBasedUpdateDriver.m`, `-downloadDriverDidFailToDownloadFileWithError:`
  → `-fallBackAndDownloadRegularUpdate`.
- **Delta signature fails, or it does not apply** (the installed app differs
  from the release it was made from, a hash check fails): the installer
  reports `SPUArchiveExtractionFailed`, and for a delta the updater falls back
  to the full DMG. `Autoupdate/AppInstaller.m` `-extractAndInstallUpdate` /
  `-unarchiverDidFailWithError:` → `SPUInstallerDriver.m` →
  `SPUCoreBasedUpdateDriver.m` `-installerDidFailToApplyDeltaUpdate`.
- **Delta applies, but the app it built fails validation** (its code
  signature): **no fallback.** `AppInstaller.m` exits with "Update validation
  was a failure" and the update fails, on every check, for every Mac on that
  version, until the delta is removed from the appcast. This is the case
  step 3 above exists for: we apply every delta and run the same codesign
  check before publishing. If it ever happens anyway, roll back (below).
- A Mac whose Sparkle.framework was altered (an architecture or localizations
  stripped) skips the delta up front: the enclosure's
  `sparkle:deltaFromSparkleExecutableSize` / `sparkle:deltaFromSparkleLocales`
  (`SUAppcastDriver.m`, `-preferredUpdateForRegularAppcastItem:`).

### Turning them off

No code change: set the repository variable, and the next release ships as it
did before deltas (one DMG, one `<enclosure>`):

```sh
gh variable set PACER_SPARKLE_DELTAS --body off -R EricAndrechek/Pacer   # off
gh variable delete PACER_SPARKLE_DELTAS -R EricAndrechek/Pacer           # back on
```

A manual run takes `-f deltas=off` too. `off`, `false` and `0` all switch them
off, in any case (`OFF`, `False`).

The delta step is bounded (20 minutes) and, on a tag push, tolerated: a failure
or timeout there, a failed delta upload, or a failed asset listing at the
appcast step each leave the release published with the full DMG and an appcast
item that names only the deltas that really are assets. A manual run is strict.

### Testing them, publishing nothing

**In CI, with the real keys.** A manual run of the Release workflow never
publishes (the release and appcast steps only run on a tag push). On a manual
run the delta step is strict: deltas from the last five releases to the
run's build must all build, apply, match, pass codesign and notarization
assessment, and sign and verify against the old apps' keys, or the run
fails. A last step adds the item to a copy of the live appcast with the same
script, applies the undo to it, and requires the delta-less item back byte
for byte; the item is in the job summary.

```sh
gh workflow run release.yml --ref <branch> -f dry_run=true
gh run watch "$(gh run list --workflow=Release --limit 1 --json databaseId --jq '.[0].databaseId')"
```

**On a Mac, with a throwaway key.** The release key is never needed and never
read: `sparkle-eddsa.swift keygen` makes a test key outside the Keychain.

```sh
T="$(mktemp -d)"
swift bin/sparkle-eddsa.swift keygen "$T/test.key"
gh release download v0.8.3 -R EricAndrechek/Pacer --pattern 'Pacer-0.8.3.dmg' --dir "$T"
bin/sparkle-deltas.sh --new "$T/Pacer-0.8.3.dmg" --out "$T/out" --from 0.8.2,0.8.1 \
  --key-file "$T/test.key" --public-key "$(swift bin/sparkle-eddsa.swift pubkey "$T/test.key")" \
  --strict          # add --sparkle-bin <dir> if Sparkle isn't resolved under build/ or Build/
cat "$T/out/summary.md" "$T/out/deltas.xml"
rm -rf "$T"
```

It never launches an app and nothing appears on screen. There is no
on-machine end-to-end run of a Sparkle client: any Sparkle client updating a
copy of Pacer keeps its state in Pacer's own defaults domain
(`com.ericandrechek.pacer`, `SUHost.m -initWithBundle:`), shares the running
app's installer service name (`SPUInstallerDriver.m`), and touches the
installed copy so LaunchServices notices it (`SUFileManager.m`), which can
register a second Pacer, widget included, beside the real one. Launching an
old Pacer to update itself would open the dashboard and run its engine on the
person's own data. A
client run belongs on a disposable machine, which is what the next section does.

### Testing the update path end to end

`.github/workflows/update-e2e.yml` (manual, and on pull requests that touch
`App/Update/`, `PacerCore/Sources/PacerCore/Update/`, `UpdateE2E/`,
`bin/update-e2e.sh` or `bin/sparkle-eddsa.swift`) runs a Sparkle client through
the real update path on a GitHub-hosted `macos-26` runner, with nobody clicking
anything. The client is `UpdateE2E/`, a small app made of Pacer's own update code
(`App/Update` compiled verbatim: `PacerUpdater`, `UpdateInstallScheduler`,
`UpdateStatus`), PacerCore and Sparkle 2.11.0, under its own bundle id. Not Pacer
itself: its build is the engine and the widget, none of which the update path
touches, and ad hoc it cannot hold its App Group.

`bin/update-e2e.sh build <dir>` builds it three times (A, B, C: builds 1, 2, 3),
signs them ad hoc inside-out as releases are signed, and zips and signs B and C
with an EdDSA key it generates (`bin/sparkle-eddsa.swift keygen`/`sign`; never
the release key). `bin/update-e2e.sh run <dir>` serves an appcast with
`python3 -m http.server` and checks, from the app's log, the server's request
log and the installed bundle:

1. A launches with B in the feed and defers it: no archive is requested. C is
   added and replaces B as the pending update, still with no download. At the
   install moment (the test app's `install-now` file makes the Mac read as idle,
   so `UpdateInstallPolicy` itself says install) A downloads C, only C, and
   relaunches into it, once.
2. C's archive answers 404: A stays on A, retries with the backoff (30 min,
   then 2 h in Pacer; the test app divides every spacing by 360, so 5 s, then
   20 s, which the job checks), never falls back to B, and installs C once the
   archive is back.

`run` refuses anywhere but a GitHub-hosted runner (or a VM that sets
`PACER_UPDATE_E2E_DISPOSABLE_MAC=yes`). `build` launches nothing and is safe
on any Mac. The test app's timings come from `UpdateInstallScheduler.Tuning`,
which only it sets.

A manual run can also rehearse a key rotation with the same app
(`-f scenarios=rotation`): [Rotating the EdDSA key](#rotating-the-eddsa-key).

**A release that bumps Sparkle is installed by the old Sparkle**, the one in the
Pacer each Mac already runs. Before it ships, run the check once more with that
version in build A and the new one in B and C, in full and by delta:

```sh
gh workflow run update-e2e.yml --ref <branch> -f scenarios=all -f client_sparkle=2.10.1
```

### The published release updating itself to a build of the branch

The test above is a stand-in app between test builds. The Pacer that people run, with its own Sparkle
and its own rules for when to install, takes only an archive that the release key signed, so only a
manual run of `release.yml` can try it: its last step, "Update from the published release (dry run)"
(`bin/update-from-release.sh`, 25 minutes at most), after "Clean up keys and ephemeral keychain", so
that the step has no key, no token and no keychain. It installs the newest release from its public
DMG into `/Applications`, with a home of invented transcripts (`bin/dev-invented.py --into-home`) and an
alert for a day's cost set the way 0.9 keeps it. `/etc/hosts` sends the site, raw.githubusercontent.com
and the hosts of Sentry and PostHog to 127.0.0.1 and telemetry is off, so no request of it is counted as
a person's Mac. The appcast with the run's DMG is served at `https://localhost:8472/` under a
certificate made in the job and trusted on that runner only (0.9 has no exception for http), and
`SUFeedURL` is set by `defaults write`. Nobody clicks: with the dashboard closed the app installs by
itself ten minutes after it started (`UpdateInstallPolicy`, "no window"); when it has downloaded the
update and not installed it by minute 13, it is quit with the quit Apple event, which Sparkle installs
at, and the log says which of the two it was. Then every check prints ok or FAIL: the new version,
signed and notarized; the app runs; `pacerd` answers; the new engine counts the old history to the
same totals by day and model (the old ones from the old store, or from `pacer usage` where the old
program has it); the old store is where it was; the alert is still set and `pacer import mac-store`
takes it in; no crash report; no `[Hang]` since the update. A failure prints the end of both logs.

### Pulling a bad release

1. **Take its item out of the appcast**, so Sparkle stops offering it: delete
   the `<item>` from `site/public/appcast.xml` on `main`, then copy it to the
   mirror ([Editing the feed by hand](#editing-the-feed-by-hand)). The GitHub
   release can stay. The site's download button
   (`pacer.andrechek.com/download/`) reads the same file, so it stops handing
   the release out with the same deploy, even though GitHub still lists the
   pulled release as latest (`site/worker/lib.ts`).
2. **Check the Homebrew cask: it does not follow the appcast.** The tap pins
   releases itself and only ever moves forward, so it keeps installing the
   pulled version (`gh api repos/EricAndrechek/homebrew-tap/contents/Casks/pacer.rb
   --jq .content | base64 -d | grep version`).
   - A **patch** release (the store's version is as before): pin the cask back
     with a PR to the tap.
   - A **minor** release changed every store it ran on, and the engine of the
     version before it refuses a newer store. Pinning back would give a brew
     user who already has it a Pacer that can't read their data. Ship the fix
     as the next version instead; the tap moves forward to it.
   - **1.0.0** keeps its data in a place of its own and leaves 0.9's store as it
     was, until a person frees that space in Settings. So the cask can go back
     to 0.9.23.

   0.9.0 (2026-11-13) is the case this is from: the appcast was pulled within
   hours, the cask stayed on 0.9.0 until 0.9.1 shipped.

### Rolling back delta updates

In order of how fast they act. None of them needs a new build.

1. **Stop new releases from carrying deltas:** set `PACER_SPARKLE_DELTAS=off`
   (above).
2. **Take a release's deltas out of the live appcast.** Clients read the feed
   on every check, so this is the real undo. Do it when no Release run is in
   progress (`gh run list --workflow=Release --limit 1`), because it pushes to
   the same branches the publish step does. The script refuses to write unless
   the only change is the removed `<sparkle:deltas>` blocks: every item and
   full `<enclosure>` stays byte for byte. It edits `main`'s copy, and the
   mirror is then made the same bytes:

   ```sh
   git fetch origin main
   W="$(mktemp -d)/site"
   git worktree add --detach "$W" origin/main
   bin/appcast-drop-deltas.sh 0.8.4 "$W/site/public/appcast.xml"   # or: all
   git -C "$W" diff                                      # review: only <sparkle:deltas> lines go
   git -C "$W" commit -am "site: drop delta updates for 0.8.4"
   git -C "$W" push origin HEAD:main                     # the publish; needs the owner's go
   git worktree remove "$W"
   bin/publish-feeds.sh mirror                           # gh-pages: the same bytes (while it exists)
   ```

   Then confirm what clients get. The site serves the commit once Workers
   Builds has deployed it (a minute or three); Pages serves the mirror within
   a minute or two, and its CDN may hold the old copy ten minutes more:

   ```sh
   curl -fsSL https://pacer.andrechek.com/appcast.xml | grep -c '<sparkle:deltas>'
   curl -fsSL https://ericandrechek.github.io/Pacer/appcast.xml | grep -c '<sparkle:deltas>'
   SHIP_ALLOW_NO_DELTAS=1 bin/ship.sh verify 0.8.4         # "no delta updates in this item"
   ```

   Without `SHIP_ALLOW_NO_DELTAS=1`, `verify` fails on an item with no deltas.
   The delta step only warns when it fails on a tag push, so that failure is
   how a release that quietly lost its deltas gets noticed.

3. **Optionally delete the delta assets**, after step 2 is live:

   ```sh
   gh release view v0.8.4 --json assets --jq '.assets[].name' | grep '\.delta$'
   gh release delete-asset v0.8.4 Pacer-0.8.4-from-0.8.3.delta --yes
   ```

   Deleting them *before* the feed changes also works as an emergency stop,
   because a delta that fails to download falls back to the full DMG
   (above). It leaves the feed naming missing files, so follow it with step 2.

A delta can only reach Macs on the release it was made from, and a failed
one falls back to the full DMG in every case but the one above. The full
`<enclosure>` of each release is never touched by any of this.

## Rotating the EdDSA key

The key has never rotated. This section is what a rotation would meet,
rehearsed with a real Sparkle 2.10.1 client and throwaway keys, and the
procedure that follows from it. Nothing in it needs the release key. Every row
came out the same from a 2.10.1 client to 2.11.0 releases (2026-12-16).

### What Sparkle accepts

An installed app holds one public key (`SUPublicEDKey`, 32 bytes:
`SUSignatures.m:149`, `SUHost.m:206`) and an `<enclosure>` carries one signature
(`sparkle:edSignature`, 64 bytes: `SUSignatures.m:25`, read at
`SUAppcastItem.m:635`). Neither has an "old or new" form, and with two
`<enclosure>`s in one item only the first is read (`SUAppcast.m:143`,
`bestNodeInNodes`). A rotation is possible because an app update has two
proofs to offer and one is enough (`SUUpdateValidator.m:304-417`, "Either DSA
must be valid, or Apple Code Signing must be valid"; this is the path for an
archive that is not verified before extraction, and Pacer does not set
`SUVerifyUpdateBeforeExtraction`):

1. the archive's signature verifies with the key in the **installed** app
   (`:338-341`), or
2. the new app is validly code signed and satisfies the **installed** app's
   designated requirement (`:343-346`, `SUCodeSigningVerifier.m:26-137`).

One condition on (2): when (1) fails and the new app embeds a key, the
archive's signature must verify with the key in the **new** app, or the update
is refused whatever its code signature says (`:351-359`). When (1) passes, the
key in the new app is not looked at.

A delta has only (1). It is verified before it is unarchived, with the
installed app's key, and code signing is no fallback for it
(`AppInstaller.m:281-293`). A refused delta is not the end of the update:
Sparkle downloads the full archive in the same cycle
([What a client does when a delta goes wrong](#what-a-client-does-when-a-delta-goes-wrong)).

Pacer's releases are signed by one Developer ID team, and a release's
designated requirement names only that: Developer ID, the team, the bundle
identifier. So (2) holds between them. Checked on the published 0.8.2, 0.9.2
and 0.9.16 without launching anything, with the calls Sparkle makes
(`SecCodeCopyDesignatedRequirement` on the old app,
`SecStaticCodeCheckValidityWithErrors` on the new one with
`kSecCSCheckAllArchitectures`): 0.9.16 satisfies the designated requirement
of 0.8.2 and of 0.9.2. All three embed Sparkle 2.10.1.

### The rehearsal

`bin/update-e2e-rotation.sh` runs the update end-to-end test app
([above](#testing-the-update-path-end-to-end)) through a rotation on a
GitHub-hosted runner. Three keys are generated in the job: `a` (old), `b`
(new), `c` (a stranger's). Build 1 is what every Mac has, build 2 the
*rotation release* (it embeds `b`), build 3 the release after it. The test
apps are signed two ways, because (2) depends on it:

- **adhoc**, as the harness signs today: an ad hoc signature's designated
  requirement is its own cdhash, so no build satisfies another's and (2) never
  holds. EdDSA alone decides.
- **matched**: ad hoc with an explicit designated requirement (the bundle
  identifier), so every build satisfies every other's. It stands in for one
  Developer ID team across releases. It proves Sparkle's branch, not the
  team's certificate, which this workflow never has.

| Client holds | Offered | Code signature | Result |
| --- | --- | --- | --- |
| `a` | rotation release (embeds `b`), signed `a` | no match | **installs**, then trusts `b` |
| `b` (that client) | next release, signed `b` | no match | **installs** |
| `a` (skipped the rotation release) | next release, signed `b` | no match | **refused**, on every attempt; never falls back to the rotation release in the same feed |
| `a` (skipped) | next release, signed `b` | matches | **installs**, then trusts `b` |
| `a` (skipped) | the same feed, the release signed `b` carrying `sparkle:minimumUpdateVersion` 2 | no match | **installs the rotation release, then the next**, nobody clicking |
| `a`, then `b` | the first two rows with a delta for each step (signed like its archive) | no match | **installs both by delta** |
| `a` (skipped) | next release and a delta 1 → 3, both signed `b` | no match | delta refused, full archive **refused** |
| `a` (skipped) | the same | matches | delta refused, full archive **installs** |
| `a` | a release that embeds `c`, signed `c` | no match | **refused** |
| `a` | a release that embeds `b`, signed `c` | matches | **refused** |
| `b` | a release signed with the old key `a` | matches | **refused** |
| `b` | one item, two enclosures, signed `a` then `b` | no match | **refused** |
| `b` | one item, two enclosures, signed `b` then `a` | no match | **installs** |

Sparkle's words for the two refusals, from the client's log: "The update
archive has a new (Ed)DSA key that doesn't match the previous one, and the app
is signed with a new Code Signing identity that doesn't match code signing of
the original app", and, where the signature fits neither the installed key nor
the one in the update, "The update has a public (Ed)DSA key, but the public
key shipped with the update doesn't match the signature". Pacer records both
as `error_sparkle_4005` and counts `update.arm.download_failed`, and retries
with its usual backoff; the archive is downloaded again each time.

Run it by hand; pull requests do not:

```sh
gh workflow run update-e2e.yml -f scenarios=rotation   # or all: the update path too
```

`build` makes one build of the test app and every variant from it (a
release's version and key are only Info.plist), and launches nothing. `run`
refuses anywhere but a disposable Mac, as `bin/update-e2e.sh run` does.

What it cannot show: a Developer ID identity. `matched` shows what Sparkle
does when the designated requirement is satisfied, and the static check above
shows that Pacer's releases satisfy each other's. The two together on one
client would need two builds signed by the team on a disposable Mac. The
archives are zips, not the DMG a release ships; both are unarchived before
they are validated, by the same code (`SUPipedUnarchiver.m:71`,
`SUDiskImageUnarchiver.m:36`: `mustValidateBeforeExtraction` is `NO`).

### The procedure

Old installs do not need a rotation release to get across: they are Developer
ID signed by the same team as anything that follows, so a release signed only
with the new key installs on them by (2). The rotation release is there so
that nobody depends on (2) alone: a Mac that steps through it is carried by a
signature its own key verifies.

1. **The rotation release** (R). `project.yml`'s `SUPublicEDKey` becomes the
   new public key; the release is **signed with the old key**, its deltas
   too. Nothing else changes: a Mac on any earlier release verifies it with
   the key it has, and comes out trusting the new one.
2. **Every release after R** is signed with the new key, and its item carries
   `<sparkle:minimumUpdateVersion>` with R's `CFBundleVersion`
   (`SUAppcastDriver.m:516-520`, Sparkle 2.9.0 and later; 0.8.2 to 0.9.21 embed
   2.10.1). R's item stays in the feed, as every item does. A Mac below R is
   then offered R, installs it, and finds the newest at its catch-up check two
   minutes after it relaunches (`UpdateRetryPolicy.catchUpDelay`). A Sparkle
   older than 2.9.0 does not know the element, so such a Mac would take the
   newest directly, by (2); no release older than 0.8.2 was looked at.
3. **Deltas after R** come only from R and later. A delta from an earlier
   build would have to be signed with the old key; signed with the new one it
   is refused and costs that Mac a second download.
   `bin/sparkle-deltas.sh` already leaves such a delta out: it checks each
   delta's signature against the `SUPublicEDKey` in the app it is from. A
   tag push tolerates that. A manual Release run is strict and fails on it
   until the last five releases are all R or later, unless it runs with
   `-f deltas=off` or the delta step learns to start at R.
4. **Retire the old key** once R is published and verified. Nothing after R
   is signed with it, and nothing can be: a Mac that has rotated refuses a
   release that embeds the new key and is signed with the old one (the
   table's `b` rows), so R cannot be replaced by a later release signed the
   way R was. If R's item ever has to
   come out of the feed, take `sparkle:minimumUpdateVersion` off the later
   items in the same reviewed edit: with it left on, a Mac below R is offered
   nothing; without it, that Mac takes the newest directly, by (2).

Watch the update outcomes after the first release signed with the new key: a
Mac that refuses it reports `error_sparkle_4005`.

Not in place yet, and needed before step 2: `bin/appcast-add-item.py` has no
option for `sparkle:minimumUpdateVersion` (its `--critical-below` is the
model), and the release workflow does not pass one.

What `bin/ship.sh verify` must check, which it does not today (it verifies
every signature against the working tree's `SUPublicEDKey`, "the key has
never rotated"):

- **For R:** the DMG's signature verifies with the **previous release's**
  `SUPublicEDKey` (`git show <previous tag>:project.yml`), not with R's own.
  Today's check would fail a correct R, and pass an R signed with the new key
  by mistake. The published app's `SUPublicEDKey` is the new key (read it from
  the mounted DMG, as the `pacer` CLI check already mounts it). Each delta's
  signature verifies with the old key. R's item carries no
  `sparkle:minimumUpdateVersion`.
- **After R:** the DMG's signature verifies with the new key, which is also
  the key in the published app. Each delta verifies with the key embedded in
  the release it is from, and none is from a build below R. The item carries
  `sparkle:minimumUpdateVersion` = R's build, as does every item newer than
  R. R's item is still in the site copy and the mirror, and its signature
  still verifies with the old public key: it is what a Mac below R is
  offered.

## One-time setup

You only need to do this section before the **first** release.

### 1. Apple Developer signing

You already have a Developer ID Application certificate (Team ID
`YZXWMJ5VBY`). For CI to use it, export it as a `.p12`:

1. Open **Keychain Access**.
2. Find `Developer ID Application: Eric Andrechek (YZXWMJ5VBY)`
   under the *login* keychain → My Certificates.
3. Right-click → Export → save as `pacer-signing.p12` with a
   strong password.
4. Base64-encode it for transit:

   ```sh
   base64 -i pacer-signing.p12 | pbcopy
   ```

5. Paste into the `MACOS_CERTIFICATE` secret (see below).
   The password from step 3 goes into `MACOS_CERTIFICATE_PASSWORD`.

### 2. App Store Connect API key (for notarization)

> **Local `make install` note.** Notarizing locally needs a `notarytool`
> keychain profile named `pacer-notarization` in your login Keychain —
> a *different* thing from the CI secrets below, and not a file in
> `keys/`. It goes missing on a fresh machine or after a Keychain reset
> even when `keys/` is complete. `bin/dev-install.sh` self-heals it: when
> the profile is absent but `keys/.env` + `keys/AuthKey_*.p8` are present,
> it recreates it via `xcrun notarytool store-credentials` on the next
> install. (Or skip notarization for fast iteration:
> `PACER_DEV_SKIP_NOTARIZE=1 make install`.)

The local `pacer-notarization` keychain profile won't work in CI.
Use an API key instead:

1. App Store Connect → Users and Access → Integrations →
   App Store Connect API.
2. Create a new key with the `Developer` role.
3. Download the `.p8` file **immediately** — it's only offered once.
4. Note the **Key ID** (visible in the table) and the **Issuer ID**
   (top of the page).

The full contents of the `.p8` file (including the
`-----BEGIN PRIVATE KEY-----` / `-----END PRIVATE KEY-----` lines)
go into `NOTARY_KEY_P8`. The Key ID → `NOTARY_KEY_ID`. The Issuer ID
→ `NOTARY_ISSUER_ID`.

### 3. Sparkle EdDSA keypair

Sparkle 2.x signs updates with Ed25519 so installed clients can verify
the download. The pubkey is embedded in the app's Info.plist; the
private key signs each release.

1. Resolve the Sparkle SPM package locally once so the tools are
   on disk:

   ```sh
   xcodegen generate
   xcodebuild -resolvePackageDependencies -project Pacer.xcodeproj
   ```

2. Find Sparkle's `generate_keys`:

   ```sh
   find ~/Library/Developer/Xcode/DerivedData -name generate_keys -path "*/Sparkle*" | head -1
   ```

3. Generate a keypair. The first invocation stores the private key in
   the macOS Keychain and prints the matching public key:

   ```sh
   /path/to/generate_keys
   # → "A new key has been generated and saved in your keychain.
   #     Public key (SUPublicEDKey value): ABCDEF..."
   ```

4. Put the public key into `project.yml`, replacing the
   `PLACEHOLDER_SPARKLE_PUBLIC_KEY_REPLACE_BEFORE_RELEASE` value
   under the `Pacer` target's `info:` → `properties:` → `SUPublicEDKey`.
   Commit + push.

5. Export the private key for CI use:

   ```sh
   /path/to/generate_keys -x sparkle-private.key
   # writes the EdDSA private key in the format `sign_update -f` consumes
   ```

   CI passes the Sparkle key to `sign_update` on stdin (`-f -`), so it is never a file. The notary key and the certificate are the only secrets written to disk, as short-lived 0600 files that the step removes on exit, with a final `if: always()` step as backstop.

   Paste the contents of `sparkle-private.key` (it's a single line of
   base64-ish text) into the `SPARKLE_ED_PRIVATE_KEY` secret.

   **Then delete the local file** (`shred -u sparkle-private.key` or
   move it to a password manager) — the only copies should be the
   Keychain entry on your Mac (for local re-export if needed) and
   the GitHub Actions secret.

### 4. The site (for the appcast)

The Sparkle feed URL declared in `project.yml` is
`https://pacer.andrechek.com/appcast.xml`: `site/public/appcast.xml` on `main`,
served by the Cloudflare site, which Workers Builds deploys from GitHub. Its
one-time setup is in [`site/README.md`](../site/README.md) ("How it deploys").
The workflow's `GITHUB_TOKEN` pushes the release commit to `main`, so `main`
must accept pushes from `github-actions[bot]`; a branch rule that blocks it
blocks every release's feed.

**GitHub Pages** serves the legacy mirror, permanently, frozen once it is
turned off ([The legacy GitHub Pages mirror](#the-legacy-github-pages-mirror)):
Settings → Pages → Deploy from a branch → `gh-pages` / root. It already exists;
the publish script only starts a `gh-pages` branch if there is none.

### 5. Set the GitHub Actions secrets

The repo was pre-populated with the three secrets that don't depend on
your local cert/Apple-account state:

| Secret name | Pre-set? | Value source |
| --- | --- | --- |
| `APPLE_TEAM_ID` | ✓ already set | `YZXWMJ5VBY` |
| `KEYCHAIN_PASSWORD` | ✓ already set | auto-generated random string (only used to unlock the ephemeral CI keychain) |
| `SPARKLE_ED_PRIVATE_KEY` | ✓ already set | exported from your Keychain via `generate_keys -x` |
| `MACOS_CERTIFICATE` | needs you | base64 of the `.p12` from step 1 |
| `MACOS_CERTIFICATE_PASSWORD` | needs you | the password used to export the `.p12` |
| `NOTARY_KEY_ID` | needs you | from step 2 |
| `NOTARY_ISSUER_ID` | needs you | from step 2 |
| `NOTARY_KEY_P8` | needs you | the full contents of the `.p8` file from step 2 |
| `SENTRY_AUTH_TOKEN` | optional | a Sentry organization token (Settings → Auth Tokens). Lets `release.yml` upload dSYMs and register the release so crash reports are symbolicated; without it the step is skipped and the release still ships |
| `HOMEBREW_TAP_TRIGGER_TOKEN` | needs you | fine-grained personal access token: repository access *only* `EricAndrechek/homebrew-tap`, permission *Actions: Read and write*, nothing else. It can only start the tap's workflows; it cannot write to the tap. Used by `.github/workflows/homebrew-tap.yml`; without it the tap still follows on its six-hourly schedule. Rotate before it expires: generate a new one the same way, `gh secret set HOMEBREW_TAP_TRIGGER_TOKEN -R EricAndrechek/Pacer`, then delete the old token. |

The fastest way to set the five remaining secrets is the
[`bin/setup-release-secrets.sh`](../bin/setup-release-secrets.sh)
helper:

```sh
bin/setup-release-secrets.sh
```

It walks you through the .p12 path + password and the App Store Connect
.p8 + Key ID + Issuer ID and uses `gh secret set` to upload each, so
the values never go through the GitHub web UI's text input and never
hit your shell history (the password prompt uses `read -s`).

If you prefer the web UI, **Settings → Secrets and variables → Actions
→ New repository secret** is the manual equivalent for each one.

### 6. Smoke-test with workflow_dispatch

Before tagging the first real release, manually run the workflow with
`dry_run: true`:

1. Actions → Release → Run workflow.
2. Set `dry_run` to `true`. Click Run.

This exercises every step (signing, notarization, DMG, Sparkle sign,
delta updates, strictly) *except* publishing the GitHub Release and pushing
the feed to `main` and gh-pages, so a broken secret surfaces without polluting
the release feed.
A manual run never publishes, whatever `dry_run` says.

When it goes green, you're ready to tag.

## Failure modes worth recognizing

- **`Developer ID Application: Eric Andrechek (XXXXXXXX)` not found** —
  the `MACOS_CERTIFICATE` secret is malformed (likely a bad base64
  paste) or the `.p12` doesn't actually contain the Developer ID
  cert. Re-export and re-encode.
- **Notarization `status: Invalid`** — fetch the log line that the
  workflow prints with `xcrun notarytool log`. Most common cause:
  a binary inside the bundle wasn't signed with Hardened Runtime
  (`--options runtime`). The release workflow signs all known
  components but if you add a new bundled tool, update the signing
  loop in `release.yml`.
- **`Apple still processing (dmg)`** — Apple's notary queue
  didn't answer within `NOTARY_WAIT` (75 min) in `bin/ci-notarize.sh`. It's
  not a rejection, and it happens: 49 min for the app on 2026-10-06 (#189).
  Every submission ID is on the run page (a notice annotation and the job
  summary's Notarization table). Check one with
  `xcrun notarytool info <id> --keychain-profile pacer-notarization`; the
  profile sees CI's submissions because it's the same team. Don't
  resubmit by hand: once Apple is answering again, re-run the failed job,
  which builds and submits afresh. A stapled ticket only fits the exact
  binary it was issued for.
- **"Updates are off in builds made from source" on a Mac with a release** —
  the app was re-signed (`codesign -dv /Applications/Pacer.app` shows another
  `TeamIdentifier`, or none). Reinstall it from the DMG or Homebrew.
- **Sparkle update not detected** — check the feed the Mac reads
  (`https://pacer.andrechek.com/appcast.xml` from 0.9.4, the gh-pages mirror
  before): it must list a `sparkle:version` greater than
  what's installed. If the site's copy lacks the release, see
  [When the site's feed did not update](#when-the-sites-feed-did-not-update). Sparkle compares `CFBundleVersion` (which the
  workflow stamps with a unix timestamp), so version comparisons
  are strictly monotonic per release run.
- **`no delta from X` warning on a release** — that delta failed a check and
  was left out (the reason is in the log and the job summary); Macs on X get
  the full DMG. Nothing to fix for the release itself. A warning that the
  script exited non-zero means no deltas at all for that release.
- **Macs on one version stuck failing to update after a release** — check
  Sentry/PostHog update outcomes for that version, then roll back that
  release's deltas ([Rolling back delta updates](#rolling-back-delta-updates)).
- **`SUPublicEDKey` mismatch after rotating the keypair** — an installed
  Pacer verifies an update with the key it has, or else by its code
  signature, so a release signed with a new key still installs on a Pacer
  signed by the same team. Rotate it on purpose, with a rotation release:
  [Rotating the EdDSA key](#rotating-the-eddsa-key). Treat the private key
  the same way you'd treat a code-signing cert.

## Release-cadence notes

- `Release` workflow's `concurrency: release` group is intentionally
  `cancel-in-progress: false` — if two tags land back-to-back they
  serialize cleanly instead of one stomping the other's feed push.
- `appcast.xml` only ever grows. If you publish a bad release, tag a
  new patch and let users update past it; don't try to delete items. The
  one sanctioned edit is removing a release's `<sparkle:deltas>` block with
  `bin/appcast-drop-deltas.sh`, which leaves every item and full
  `<enclosure>` as it was.

## Soak check before tagging

`bin/ship.sh release` runs `bin/ship.sh soak` first, and refuses to tag when:
- Pacer isn't running on this Mac;
- the installed build is not the code being released: `make install` records the commit it built in `~/Library/Logs/Pacer/installed-commit`, and the soak fails if that commit differs from `HEAD` in app code (`bin/app-code-paths.sh`), or was built from a tree with uncommitted changes. It compares content, not time, so the squash merge (which restamps everything) does not fail it; without a stamp it falls back to comparing the install time with the last change;
- it has run less than `SHIP_SOAK_MIN_HOURS` (default 1; overnight is better);
- macOS filed any crash report of Pacer or its engine (`Pacer-*.ips`, `pacerd-*.ips`) since the install (Retired/ included).

It also prints the hangs and the awake stall lines since the install, so you can compare with the previous build. `SHIP_SKIP_SOAK=1` skips it, for an emergency fix only.

Why: 0.9.0 was tagged about 2.5 h after its code was installed. It crashed on the owner's Mac about 2 h after that (the log writer's stack grew with every line), and every 0.9.0 install had the same crash. Run `make install` first, then open the PR: CI and the release run take long enough to give the soak its hour.
