# Pacer dev workflow.
#
# Single-binary architecture: data collection runs inside the app
# process (FSEvents + OAuth poller live in `App/Background/`). There
# is no separate daemon binary anymore.
#
# This Makefile is the single entry point for AI and humans alike.
# All non-trivial logic lives in `bin/dev-*.sh` so each step is
# inspectable and individually runnable.
#
# Common flows:
#
#   First-time setup  : make install
#   After AI changes  : make install        (idempotent — handles upgrade)
#   Watch logs        : make logs
#   Quick health check: make status
#   Tear down         : make uninstall
#
# `make help` lists everything with one-line descriptions.

# Use bash so the recipes can rely on bash features (heredocs, [[ ]]).
SHELL := /bin/bash

# Paths used throughout. Quoted in recipes when expanded.
REPO_ROOT      := $(shell pwd)
# Informational only — dev-install.sh resolves the real path post-build
# (Xcode's <derivedDataPath>/[Build/]Products nesting is version-dependent).
BUILD_OUTPUT   := $(REPO_ROOT)/Build/Products/Debug/Pacer.app
INSTALLED_APP  := /Applications/Pacer.app
LOG_DIR        := $(HOME)/Library/Logs/Pacer
LOG_ERR        := $(LOG_DIR)/Pacer.err.log
STORE_DIR      := $(HOME)/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer
LEGACY_STORE   := $(HOME)/Library/Group Containers/group.com.ericandrechek.pacer

# Heavy local targets run at utility QoS (`taskpolicy -c utility`: below the
# owner's apps, on any core they leave free) and, while the Mac is busy, with
# half the cores (#532). PACER_FOREGROUND=1 opts out; CI is untouched; install
# is the owner's own build and never uses these. See bin/build-env.sh.
BG := $(shell bin/build-env.sh prefix)
# A machine-wide cap on how many heavy steps run at once (PACER_HEAVY_SLOTS,
# default 2): test, verify, test-ingest-parity, ingest-harness, upgrade-matrix.
# Empty under CI, PACER_FOREGROUND=1, PACER_HEAVY_SLOTS=0, or inside a step that
# already holds a slot. See bin/heavy-slot.py.
HEAVY := $(shell bin/build-env.sh slot)
SLOT = $(if $(HEAVY),$(HEAVY) -l "$(notdir $(CURDIR)) $@" --)

# Mark targets that don't produce a file as PHONY so make doesn't
# get confused if a file with the same name appears.
.PHONY: help build vendor fetch-weights prune verify verify-changed test test-changed test-make-summary test-dev-changed test-heavy-slots test-dev-slots app install uninstall reinstall \
        logs logs-tail widget-log status open clean-data perf-snapshot screenshots verify-data \
        verify-archive test-ingest-parity ingest-harness archive-metadata-gate upgrade-matrix lint-hangs \
        assign-accounts reassign-account \
        pricing-snapshot

# Default target — show help so a bare `make` doesn't do something
# surprising.
.DEFAULT_GOAL := help

help:  ## Show this help.
	@printf "Pacer dev workflow\n\n"
	@printf "Targets:\n"
	@awk 'BEGIN {FS = ":.*?## "} /^[a-zA-Z_-]+:.*?## / {printf "  \033[1m%-18s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)
	@printf "\nLog file: %s\n" "$(LOG_ERR)"
	@printf "Installed app: %s\n" "$(INSTALLED_APP)"

# ------------------------------------------------------------------
# Build / test
# ------------------------------------------------------------------

vendor:  ## Make sure Vendor/DuckDB.xcframework and the bundled forecast weights are here (cloned, copied or fetched), and pacerd built from core/ for this Mac. Every build target runs it first.
	@$(REPO_ROOT)/bin/dev-vendor.sh
	@$(REPO_ROOT)/bin/fetch-forecast-weights.sh
	@$(BG) $(REPO_ROOT)/bin/build-pacerd.sh

fetch-weights:  ## Fetch the forecast networks Pacer bundles (Timestral 5M + 28M) into Vendor/ForecastWeights, SHA-256 pinned. `make vendor` runs it.
	@$(REPO_ROOT)/bin/fetch-forecast-weights.sh --verify

prune:  ## Remove worktrees + branches already merged into main (squash merges included), older than a day. A built worktree is ~1–2 GB.
	@wt step prune --foreground

verify: vendor  ## Verification build of every target (no signing, no install). PACER_BUILD_CACHE=1 shares compiled results across worktrees: for a worktree built once, not one you edit in (bin/build-env.sh).
	@# A fresh worktree clones another's resolved packages instead of
	@# downloading 3.7 GB again (bin/dev-seed-packages.sh).
	@bin/dev-seed-packages.sh
	@bin/dev-generate.sh
	@# pipefail: the grep below always succeeds, so without it a failed build
	@# exited 0 and `make verify` passed code that does not compile.
	@set -o pipefail; $(SLOT) $(BG) xcodebuild -project Pacer.xcodeproj -scheme Pacer -configuration Debug \
		$$(bin/build-env.sh xcode-jobs) \
		-destination 'platform=macOS' \
		-derivedDataPath "$(REPO_ROOT)/Build" \
		CODE_SIGN_IDENTITY="" CODE_SIGNING_REQUIRED=NO CODE_SIGNING_ALLOWED=NO \
		$$(bin/build-env.sh xcode-cache "$(REPO_ROOT)") \
		$$(bin/build-git-info.sh "$(REPO_ROOT)") \
		build | (grep -E '(error:|warning:|FAILED|SUCCEEDED)' || true)
	@bin/dev-generate.sh --sync

verify-changed:  ## `make verify`, unless nothing the app build reads changed since origin/main (BASE=…): docs, tests, research, site and CI-only changes skip it.
	@if [ "$$(bin/dev-changed.py build)" = YES ]; then $(MAKE) --no-print-directory verify; \
		else echo "verify-changed: no build input changed; nothing to verify"; fi

# Convenience alias.
build: verify  ## Alias for `verify`.

verify-archive:  ## Prove the DuckDB archive can give back every field it was given (14 days, read-only). Quits Pacer for the lock, then restarts it.
	@osascript -e 'quit app "Pacer"' 2>/dev/null || true
	@for i in $$(seq 1 30); do pgrep -x Pacer >/dev/null || break; sleep 1; done; sleep 2
	@PACER_ARCHIVE_ROUNDTRIP=1 /Applications/Pacer.app/Contents/MacOS/Pacer 2>&1 | grep -E 'roundtrip|^\[Pacer\]' || true
	@open -g -a Pacer

assign-accounts:  ## Assign historical usage to an account. SPEC='<accountId>|<fromISO|->|<throughISO|->[;…]' or SPEC=list. Quits Pacer for the store, then restarts it.
	@osascript -e 'quit app "Pacer"' 2>/dev/null || true
	@for i in $$(seq 1 30); do pgrep -x Pacer >/dev/null || break; sleep 1; done; sleep 2
	@PACER_ACCOUNT_ASSIGN='$(SPEC)' /Applications/Pacer.app/Contents/MacOS/Pacer 2>&1 | grep -E "^(assign|accounts|unattributed|every|activation|  |\[Pacer\])" || true
	@open -g -a Pacer

reassign-account:  ## Move history between accounts. FROM=<ISO> TO=<ISO|now> WRONG=<accountId> RIGHT=<accountId>. The running app applies it on its next scan; no restart.
	@test -n "$(FROM)" -a -n "$(TO)" -a -n "$(WRONG)" -a -n "$(RIGHT)" || { echo "usage: make reassign-account FROM=… TO=…|now WRONG=… RIGHT=…"; exit 2; }
	@to='$(TO)'; [ "$$to" = now ] && to=$$(date -u +%Y-%m-%dT%H:%M:%SZ); \
	tmp="$(STORE_DIR)/.account-reassign.json.tmp"; \
	printf '{"from":"%s","to":"%s","wrongAccount":"%s","rightAccount":"%s"}\n' '$(FROM)' "$$to" '$(WRONG)' '$(RIGHT)' > "$$tmp" && \
	mv "$$tmp" "$(STORE_DIR)/account-reassign.json" && \
	echo "queued [$(FROM) … $$to) $(WRONG) → $(RIGHT); watch: grep reassign $(LOG_ERR)"

verify-data:  ## Check every rollup against the raw samples in the REAL store. Read-only; exits non-zero on any inconsistency.
	@$(REPO_ROOT)/bin/dev-verify-data.sh

test:  ## Run the PacerCore unit + ground-truth tests, all of them. FILTER='<regex>' runs only the matching ones (swift test --filter).
	@# PACER_ISOLATED_DEFAULTS keeps the suite off the machine's App Group
	@# defaults. Tests publish fixture account ids through the same keys the
	@# running app reads, and one leaked `orgA` scoped the live app (and the
	@# screenshot renderer) to an account with no rows. PacerPreferences also
	@# detects a test process on its own; this is the half that cannot drift.
	@# The recipe exits with `swift test`'s own status, saved before anything
	@# is printed. Each test process leaves a per-process defaults
	@# plist in ~/Library/Preferences (cfprefsd writes it back even after the
	@# domain is removed), so they are swept here, whatever the result (#336).
	@# The full output goes to a log, and bin/test-summary.sh shows every test
	@# run's summary line and names every test that failed (#668).
	@# FILTER is read unexpanded (make's value function): a pattern may hold
	@# characters make would expand. test-changed passes PACER_TEST_FILTER.
	@# Leak guard (bin/test-leak-guard.sh): every test process writes into a
	@# private temp root removed at exit (PacerTestSandbox), so the run must add
	@# nothing to $$TMPDIR or ~/Library/Preferences; if it does, the target fails
	@# and names the files.
	@mkdir -p PacerCore/.build; log="$(CURDIR)/PacerCore/.build/make-test.log"; snap="$(CURDIR)/PacerCore/.build/leak-before.txt"; \
		filter='$(value FILTER)'; filter="$${filter:-$${PACER_TEST_FILTER:-}}"; \
		bin/test-leak-guard.sh before "$$snap"; \
		cd PacerCore && PACER_ISOLATED_DEFAULTS=1 $(SLOT) $(BG) swift test $$(../bin/build-env.sh swift-jobs) \
			$${filter:+--filter "$$filter"} >"$$log" 2>&1; \
		status=$$?; ../bin/test-summary.sh "$$log" $$status; \
		rm -f "$$HOME"/Library/Preferences/pacer.testprocess.*.plist; \
		cd "$(CURDIR)" && bin/test-leak-guard.sh after "$$snap" || status=1; exit $$status

test-changed:  ## Run only the PacerCore suites the change since origin/main (BASE=…) reaches, plus a smoke set; everything when unsure. The inner loop's test: the full `make test` stays the gate. See bin/dev-changed.py.
	@sel="$$(bin/dev-changed.py tests)" || exit $$?; \
	case "$$sel" in \
		NONE) echo "test-changed: nothing to run";; \
		ALL) $(MAKE) --no-print-directory test;; \
		*) PACER_TEST_FILTER="$$sel" $(MAKE) --no-print-directory test;; \
	esac

test-make-summary:  ## Self-test of bin/test-summary.sh (what `make test` shows of its log): several runs, failures named, a build that fails, a process that dies. Seconds, no build.
	@bin/test-summary.sh --self-test

test-dev-changed:  ## Self-test of bin/dev-changed.py (what `make test-changed` selects): new, untracked, renamed suites in a linked worktree. Seconds, no build.
	@python3 -I bin/dev-changed-test.py

test-heavy-slots:  ## Self-test of the heavy-step slot lock (bin/heavy-slot.py): cap, killed holder, nesting, bypass, waiting line, signals. Seconds, no build.
	@python3 -I bin/heavy-slot-test.py

test-dev-slots:  ## Self-test of the warm builder slots (bin/dev-slot.sh) in a throwaway repo: distinct slots, held not reissued, release refuses unpushed work, stale-lock reclaim, clean keeps build products, stdout contract. Seconds, no build.
	@python3 -I bin/dev-slot-test.py

lint-hangs:  ## Flag the code shapes behind production hangs and the 0.9.0 crash (sync XPC on main, @Query in always-mounted views, formatters in view bodies, stderr writes, store work in a hop to main), and the shapes Xcode 16's type checker times out on in CI (#580). A grep; seconds. See bin/lint-hang-patterns.sh, bin/lint-xcode16-shapes.py.
	@bin/lint-hang-patterns.sh --self-test
	@bin/lint-hang-patterns.sh
	@python3 -I bin/lint-xcode16-shapes.py --self-test
	@python3 -I bin/lint-xcode16-shapes.py

test-ingest-parity: vendor  ## Both ingest paths (line parser, DuckDB importer) over one fixture tree must leave identical rows (#334). CI runs it.
	@snap="$(CURDIR)/PacerCore/.build/leak-before.txt"; mkdir -p PacerCore/.build; bin/test-leak-guard.sh before "$$snap"; \
		$(SLOT) $(BG) bin/dev-ingest-parity.sh --fixtures; status=$$?; \
		rm -f "$$HOME"/Library/Preferences/pacer.testprocess.*.plist; \
		bin/test-leak-guard.sh after "$$snap" || status=1; exit $$status

archive-metadata-gate:  ## #275's differential gate: an independent Python pass over CLAUDE=<frozen claude dir> against ARCHIVE=<archive copy>'s metadata tables, per day (turn starts by origin, tool calls and result sizes by tool), within 0.5%. Needs the duckdb CLI. See bin/dev-archive-metadata-gate.py.
	@python3 -I bin/dev-archive-metadata-gate.py "$(CLAUDE)" "$(ARCHIVE)"

ingest-harness: vendor  ## Rule 8 for a branch, no app launch: ingest CLAUDE=<frozen claude dir> into STORE=<store copy> (or a new store), print TOTALS + per-phase time and bytes written. ARCHIVE=, RESTORE=1 (restore from ARCHIVE, #526), OUT=, CONFIG=debug optional. See bin/dev-ingest-harness.sh.
	@PACER_INGEST_CLAUDE_DIR="$(CLAUDE)" PACER_INGEST_STORE="$(STORE)" PACER_INGEST_ARCHIVE="$(ARCHIVE)" \
		PACER_INGEST_RESTORE="$(RESTORE)" \
		PACER_INGEST_CONFIG="$(or $(CONFIG),release)" \
		$(SLOT) $(BG) bin/dev-ingest-harness.sh "$(or $(OUT),$(TMPDIR)pacer-ingest-harness)"

upgrade-matrix: vendor  ## Skipped releases: open each of the last LAST=5 releases' stores (or TAGS="v0.8.0 …") with this tree in one step; rows, totals, verify-data, archive and a quiet second launch must hold. CLAUDE=<frozen claude dir> required; STORE=<a real store copy> optional; stores cached in CACHE= (outside the repo). No app launch. See bin/upgrade-matrix.sh.
	@PACER_MATRIX_CLAUDE_DIR="$(CLAUDE)" PACER_MATRIX_TAGS="$(TAGS)" PACER_MATRIX_LAST="$(LAST)" \
		PACER_MATRIX_CACHE="$(CACHE)" PACER_MATRIX_OUT="$(OUT)" PACER_MATRIX_STORE="$(STORE)" \
		$(SLOT) $(BG) bin/upgrade-matrix.sh

verify-tooltip:  ## THE ONE SCREEN-TOUCHING CHECK. Takes the cursor for ~4s — only run it with the machine owner's explicit go-ahead, for that run. See AGENTS.md "Never take over the machine".
	@bin/verify-menubar-tooltip.sh

pricing-snapshot:  ## Refresh the embedded pricing snapshot (LiteLLM main + models.dev anthropic gap-fill). Commit the resulting JSON.
	@bin/update-pricing-snapshot.sh

screenshots: verify  ## README screenshots: real window, synthetic data. CI → docs/screenshots; locally APPROVED=1 → screenshots/preview (captures the screen invisibly — see bin/dev-screenshots.sh).
	@bin/dev-screenshots.sh $(if $(APPROVED),--owner-approved,)

app: vendor  ## Signed Debug build of Pacer.app (output: Build/Build/Products/Debug/Pacer.app).
	@bin/dev-seed-packages.sh
	@bin/dev-generate.sh
	@set -o pipefail; $(SLOT) $(BG) xcodebuild -project Pacer.xcodeproj -scheme Pacer -configuration Debug \
		$$(bin/build-env.sh xcode-jobs) \
		-destination 'platform=macOS' \
		-derivedDataPath "$(REPO_ROOT)/Build" \
		-allowProvisioningUpdates \
		$$(bin/build-git-info.sh "$(REPO_ROOT)") \
		build | (grep -E '(error:|warning:|FAILED|SUCCEEDED)' || true)
	@bin/dev-generate.sh --sync

resolve-packages:  ## After editing a package pin in project.yml: regenerate, resolve, and write the result back to the tracked Package.resolved.
	@bin/dev-generate.sh
	@xcodebuild -resolvePackageDependencies -project Pacer.xcodeproj -scheme Pacer -clonedSourcePackagesDirPath "$(REPO_ROOT)/Build/SourcePackages" >/dev/null
	@bin/dev-generate.sh --sync

# ------------------------------------------------------------------
# Install / uninstall
# ------------------------------------------------------------------

install: vendor  ## Build + sign + notarize + copy to /Applications. Cleans up legacy daemon registration. Quits and re-opens Pacer.app if it was running. Idempotent. CONFIGURATION=Release builds what users run.
	@PACER_BUILD_CONFIGURATION="$(or $(CONFIGURATION),Debug)" $(REPO_ROOT)/bin/dev-install.sh

uninstall:  ## Quit GUI + remove /Applications/Pacer.app + clean up legacy daemon plist. Preserves SwiftData and logs.
	@$(REPO_ROOT)/bin/dev-uninstall.sh

# `reinstall` captures whether Pacer.app is currently running BEFORE
# either step touches it, then asks dev-install.sh to restore the GUI
# at the end — otherwise the user's app would silently disappear
# across the uninstall→install boundary.
reinstall:  ## Uninstall and reinstall (preserves GUI state). Use when something feels wedged.
	@app_was_running=0; \
	if pgrep -f '/Pacer\.app/Contents/MacOS/Pacer$$' >/dev/null 2>&1; then app_was_running=1; fi; \
	$(MAKE) uninstall && \
	if [ "$$app_was_running" = "1" ]; then \
		"$(REPO_ROOT)/bin/dev-install.sh" --restore-app; \
	else \
		"$(REPO_ROOT)/bin/dev-install.sh"; \
	fi

# ------------------------------------------------------------------
# Observation
# ------------------------------------------------------------------

logs:  ## tail -f the app's stderr log. Ctrl-C to exit.
	@if [ ! -f "$(LOG_ERR)" ]; then \
		echo "Log not yet created at $(LOG_ERR). App may not be running yet."; \
		echo "Run 'make status' for diagnosis or 'make install' to start."; \
		exit 0; \
	fi
	@tail -F "$(LOG_ERR)"

logs-tail:  ## Print the last 100 lines of the app log (for AI use).
	@if [ ! -f "$(LOG_ERR)" ]; then \
		echo "(no log yet at $(LOG_ERR))"; \
	else \
		tail -n 100 "$(LOG_ERR)"; \
	fi

widget-log:  ## Every widget timeline macOS granted (last 50 lines of the App Group's widget-refreshes.log), then the app's hourly [Widgets] summaries. N=<lines> for more.
	@WLOG="$(STORE_DIR)/widget-refreshes.log"; \
	if [ ! -f "$$WLOG" ]; then \
		echo "(no widget timelines recorded yet at $$WLOG)"; \
	else \
		echo "==> $$WLOG (last $(or $(N),50))"; \
		tail -n $(or $(N),50) "$$WLOG"; \
	fi; \
	echo; echo "==> hourly summaries in $(LOG_ERR)"; \
	grep -h '\[Widgets\] last hour' "$(LOG_ERR).1" "$(LOG_ERR)" 2>/dev/null | tail -n 24 || true

status:  ## Show install state, app PID, log file sizes, recent log lines.
	@$(REPO_ROOT)/bin/dev-status.sh

open:  ## Open Pacer.app from /Applications.
	@if [ ! -d "$(INSTALLED_APP)" ]; then \
		echo "ERROR: $(INSTALLED_APP) not installed. Run 'make install' first."; exit 1; \
	fi
	@open "$(INSTALLED_APP)"

perf-snapshot:  ## Capture CPU sample + top + log + sqlite stats for the running Pacer.app. No GUI interaction. Output: ~/Library/Logs/Pacer/perf-snapshots/<ts>/summary.txt
	@$(REPO_ROOT)/bin/dev-perf-snapshot.sh

# ------------------------------------------------------------------
# Destructive utilities (no shortcut alias; user must spell it out)
# ------------------------------------------------------------------

clean-data:  ## DESTRUCTIVE: also remove SwiftData store and logs. Prompts for confirmation.
	@echo "About to remove:"
	@echo "  $(STORE_DIR)/pacer.sqlite (and -wal/-shm)"
	@echo "  $(LEGACY_STORE)/pacer.sqlite (and -wal/-shm)  [pre-Sequoia container]"
	@echo "  $(LOG_DIR)/*"
	@read -p "Continue? [y/N] " yn; \
	if [ "$$yn" = "y" ] || [ "$$yn" = "Y" ]; then \
		rm -f "$(STORE_DIR)/pacer.sqlite" "$(STORE_DIR)/pacer.sqlite-wal" "$(STORE_DIR)/pacer.sqlite-shm"; \
		rm -f "$(LEGACY_STORE)/pacer.sqlite" "$(LEGACY_STORE)/pacer.sqlite-wal" "$(LEGACY_STORE)/pacer.sqlite-shm"; \
		rm -f "$(LOG_DIR)"/*.log; \
		echo "Wiped."; \
	else \
		echo "Cancelled."; \
	fi

.PHONY: record record-relaunch
## Record Pacer's window (only Pacer's pixels) through a scenario, lined up with
## the log — see bin/dev-record.sh. RECORDS THE SCREEN: owner's go-ahead only.
## Usage: make record SCENARIO=relaunch|tabs|idle APPROVED=1  (without APPROVED: plan only)
record:
	@SCENARIO=$(or $(SCENARIO),relaunch) bin/dev-record.sh $(if $(APPROVED),--owner-approved,)
record-relaunch:
	@SCENARIO=relaunch bin/dev-record.sh $(if $(APPROVED),--owner-approved,)

.PHONY: render-live
## Render the real cards against the real store to PNGs (see bin/dev-render-live.sh).
## Every page by default, the menu bar's dropdown (`menu`) among them, with the
## live meter's estimates as the app shows them.
## Usage: make render-live            (all accounts + each account)
##        make render-live SCOPES=all
##        make render-live PAGES=menu,pace
##        make render-live UNPRICED=claude-opus-4-7   (draw that model as price pending)
##        make render-live PAGES=history COLLECTION=auto   (History and Projects scoped to each collection;
##                                         or COLLECTION=<name or id>[,…])
##        make render-live PAGES=historySwitch COLLECTION=auto   (History caught mid-switch to each
##                                         collection, its read held; logs a ✓/✗ verdict per image)
##        make render-live PAGES=pace,resetMarks   (a used limit reset, #594: on the card where the
##                                         readings hold one, and on made-up readings that do)
render-live:
	@PACER_RENDER_PAGES="$(PAGES)" PACER_RENDER_COLLECTION="$(COLLECTION)" PACER_RENDER_UNPRICED="$(UNPRICED)" bin/dev-render-live.sh "$(or $(SCOPES),auto)" "$(or $(OUT),$(PWD)/screenshots/live)"
