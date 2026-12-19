#!/usr/bin/env bash
# Rerun the Swift reference end to end: ingest a frozen Claude folder into a
# NEW store with the Swift harness, then export it. The harness is in Pacer 0.9 only. Usage:
#   git worktree add --detach <folder> v0.9.23
#   PACER_0_9=<folder> core/tools/parity/rerun.sh <run name>      (default: run)
# Everything lands in $PARITY_HOME (default ~/.local/share/pacer-core-parity),
# outside the repo. Freeze the transcripts first, see README.md.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="${PACER_0_9:?a checkout of v0.9.23, as in the header}"
HOME_DIR="${PARITY_HOME:-$HOME/.local/share/pacer-core-parity}"
NAME="${1:-run}"
[ -d "$HOME_DIR/claude/projects" ] || { echo "freeze first: see README.md" >&2; exit 1; }
rm -rf "$HOME_DIR/$NAME"; mkdir -p "$HOME_DIR/$NAME"
( cd "$REPO" && time make ingest-harness CLAUDE="$HOME_DIR/claude" OUT="$HOME_DIR/$NAME" ) | tee "$HOME_DIR/$NAME.log"
cp "$HOME_DIR/$NAME/run/pacer.sqlite" "$HOME_DIR/$NAME.sqlite"
python3 -I "$HERE/export_swift.py" "$HOME_DIR/$NAME.sqlite" "$HOME_DIR/$NAME.tsv" "$HOME_DIR/claude"
