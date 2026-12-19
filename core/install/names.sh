#!/bin/sh
# Takes every name out of a program but those of Pacer's own functions, so that a crash
# report can say which of them it was in (core/docs/reports.md). All names would be a fifth
# of the program, and these are a hundredth.
#
#   core/install/names.sh PROGRAM NEW-PROGRAM
set -eu

work=$(mktemp -d)
trap 'rm -r "$work"' EXIT

# Each as it is in the program, and beside it as it is in the source.
nm --defined-only "$1" | awk '$2 ~ /[tT]/ { print $3 }' | sort -u >"$work/names"
c++filt <"$work/names" >"$work/readable"
paste -d '|' "$work/names" "$work/readable" >"$work/both"
# `pacer::main`, `<pacer_engine::Engine>::catch_up`, and what we wrote for a trait.
grep -E '\|<*pacer|\|<.* as pacer' "$work/both" | cut -d '|' -f 1 >"$work/ours"
objcopy --strip-all --keep-symbols="$work/ours" "$1" "$2"
echo "names.sh: kept $(wc -l <"$work/ours") of $(wc -l <"$work/names") names"
