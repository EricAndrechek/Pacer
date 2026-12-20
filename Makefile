# Pacer dev workflow.
#
# Pacer.app shows what its engine knows: `pacerd`, the Rust program from
# core/, which is in the bundle and which macOS runs at login
# (docs/mac-app-design.md).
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

# Heavy local targets run at utility QoS (`taskpolicy -c utility`: below the
# owner's apps, on any core they leave free) and, while the Mac is busy, with
# half the cores (#532). PACER_FOREGROUND=1 opts out; CI is untouched; install
# is the owner's own build and never uses these. See bin/build-env.sh.
BG := $(shell bin/build-env.sh prefix)
# A machine-wide cap on how many heavy steps run at once (PACER_HEAVY_SLOTS,
# default 2): test, verify, app.
# Empty under CI, PACER_FOREGROUND=1, PACER_HEAVY_SLOTS=0, or inside a step that
# already holds a slot. See bin/heavy-slot.py.
HEAVY := $(shell bin/build-env.sh slot)
SLOT = $(if $(HEAVY),$(HEAVY) -l "$(notdir $(CURDIR)) $@" --)

# Mark targets that don't produce a file as PHONY so make doesn't
# get confused if a file with the same name appears.
.PHONY: help build vendor prune verify verify-changed test test-changed test-make-summary test-dev-changed test-heavy-slots test-dev-slots app install uninstall reinstall \
        logs logs-tail widget-log status open perf-snapshot screenshots lint-hangs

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

vendor:  ## Build pacerd from core/ for this Mac, into Vendor/pacerd. Every build target runs it first.
	@$(BG) $(REPO_ROOT)/bin/build-pacerd.sh

prune:  ## Remove worktrees + branches already merged into main (squash merges included), older than a day. A built worktree is ~1–2 GB.
	@wt step prune --foreground

# Also for `vendor`, which it runs first.
verify: export PACER_ENGINE_QUICK = 1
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

test:  ## Run the PacerCore tests, all of them. FILTER='<regex>' runs only the matching ones (swift test --filter).
	@# PACER_ISOLATED_DEFAULTS keeps the suite off the machine's App Group
	@# defaults, which the running app reads. PacerPreferences also detects a
	@# test process on its own; this is the half that cannot drift.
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

lint-hangs:  ## Flag the code shapes behind production hangs and the 0.9.0 crash (sync XPC on main, formatters in view bodies, stderr writes), and the shapes Xcode 16's type checker times out on in CI (#580). A grep; seconds. See bin/lint-hang-patterns.sh, bin/lint-xcode16-shapes.py.
	@bin/lint-hang-patterns.sh --self-test
	@bin/lint-hang-patterns.sh
	@python3 -I bin/lint-xcode16-shapes.py --self-test
	@python3 -I bin/lint-xcode16-shapes.py

verify-tooltip:  ## THE ONE SCREEN-TOUCHING CHECK. Takes the cursor for ~4s — only run it with the machine owner's explicit go-ahead, for that run. See AGENTS.md "Never take over the machine".
	@bin/verify-menubar-tooltip.sh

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

uninstall:  ## Quit GUI + remove /Applications/Pacer.app + its engine's login agent. What Pacer stored and its logs stay.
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

perf-snapshot:  ## What the running Pacer and its engine cost: processor time, memory, where the app spends it. Only looks. Output: ~/Library/Logs/Pacer/perf-snapshots/<time>/summary.txt
	@$(REPO_ROOT)/bin/dev-perf-snapshot.sh

.PHONY: record record-relaunch
## Record Pacer's window (only Pacer's pixels) through a scenario, lined up with
## the log — see bin/dev-record.sh. RECORDS THE SCREEN: owner's go-ahead only.
## Usage: make record SCENARIO=relaunch|tabs|idle APPROVED=1  (without APPROVED: plan only)
record:
	@SCENARIO=$(or $(SCENARIO),relaunch) bin/dev-record.sh $(if $(APPROVED),--owner-approved,)
record-relaunch:
	@SCENARIO=relaunch bin/dev-record.sh $(if $(APPROVED),--owner-approved,)

.PHONY: render-live
## Draw the app's views with a daemon's real numbers to PNGs, without a window
## (bin/dev-render-live.sh).
## Usage: make render-live                (all accounts together, then each)
##        make render-live SCOPES=all
##        make render-live PAGES=menu,label
##        make render-live PAGES=menu HOLD=60   (what the page costs while it is open)
##        make render-live PAGES=history SETTINGS=pacer.history.range=7d
##        make render-live STILL=1       (at the moment of the README's pictures)
##        make render-live APP=<a Pacer.app> PACER_SOCKET=<a daemon's socket>
## bin/dev-invented.py starts a daemon with an invented history.
render-live:
	@PACER_RENDER_PAGES="$(PAGES)" PACER_RENDER_APP="$(APP)" PACER_RENDER_HOLD="$(HOLD)" PACER_RENDER_SETTINGS="$(SETTINGS)" PACER_RENDER_STILL="$(STILL)" bin/dev-render-live.sh "$(or $(SCOPES),auto)" "$(or $(OUT),$(PWD)/screenshots/live)"
