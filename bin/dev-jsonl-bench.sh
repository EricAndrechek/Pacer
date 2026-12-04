#!/usr/bin/env bash
#
# dev-jsonl-bench.sh — the line scanner's read path, stage by stage, on a frozen
# copy of real transcripts, plus its differential against the reference read
# path (`JSONLIngestBench`, PacerCore tests). Launches nothing.
#
#   bin/dev-jsonl-bench.sh <frozen claude dir> [out dir]
#
# The dir holds `projects/` (`cp -c -R ~/.claude/projects <dir>/`, or a sample
# of it). Builds the bench in release in a throwaway package beside PacerCore,
# as dev-ingest-harness.sh does: a debug build is 10-50x slower in exactly the
# loops it measures. Prints `[bench]` lines (bytes, wall, MB/s, CPU seconds,
# retired instructions per stage) and a `[diff]` line (the scanner's totals,
# and whether every entry matched the reference's).
#
#   PACER_JSONL_BENCH_REPS   runs per stage, best kept (default 1)
#   PACER_JSONL_BENCH_ONLY   stages | diff (default both)
#   PACER_JSONL_BENCH_SOURCE source tree to build (default: this repo), for a "before"

set -euo pipefail
DIR="${1:-}"
[ -n "$DIR" ] && [ -d "$DIR/projects" ] || { sed -n '2,/^set -euo/p' "$0" | grep '^#' | sed 's/^# \{0,1\}//'; exit 64; }
DIR="$(cd "$DIR" && pwd)"
case "$DIR" in "$HOME/.claude"|"$HOME/.config/claude")
  echo "refusing the live transcripts: freeze a copy (cp -c -R ~/.claude/projects <dir>/)" >&2; exit 1 ;; esac
OUT="${2:-${TMPDIR:-/tmp}/pacer-jsonl-bench}"
mkdir -p "$OUT"; OUT="$(cd "$OUT" && pwd)"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$(cd "${PACER_JSONL_BENCH_SOURCE:-$REPO}" && pwd)"

PKG="$OUT/pkg"
mkdir -p "$PKG/Tests/JSONLIngestBench"
cp "$SRC/PacerCore/Tests/PacerCoreTests/JSONLIngestBench.swift" "$PKG/Tests/JSONLIngestBench/"
cat > "$PKG/Package.swift" <<PKG
// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "JSONLIngestBench",
    platforms: [.macOS(.v15)],
    dependencies: [.package(path: "$SRC/PacerCore")],
    targets: [
        .testTarget(name: "JSONLIngestBench", dependencies: [
            .product(name: "PacerCore", package: "PacerCore"),
        ]),
    ]
)
PKG
FLAGS=(-c release -Xswiftc -enable-testing --package-path "$PKG")
echo "building $SRC (release)…"
if ! swift build "${FLAGS[@]}" --build-tests > "$OUT/build.log" 2>&1; then
  grep -E "error:" "$OUT/build.log" | head -20
  echo "BUILD FAILED — see $OUT/build.log"; exit 1
fi
case "${PACER_JSONL_BENCH_ONLY:-}" in
  stages) FILTER="JSONLIngestBench/stages" ;;
  diff) FILTER="JSONLIngestBench/(scannerMatchesTheReference|everySkippedLineMakesNoEntry|everyTimestampReadsAsTheFormatterReadsIt)" ;;
  *) FILTER="JSONLIngestBench" ;;
esac
PACER_JSONL_BENCH_DIR="$DIR" PACER_ISOLATED_DEFAULTS=1 \
  swift test "${FLAGS[@]}" --skip-build --filter "$FILTER" > "$OUT/log.txt" 2>&1 \
  || echo "FAILED — see $OUT/log.txt"
grep -E "^\[(bench|diff)\]|✘|passed|failed" "$OUT/log.txt" || true
