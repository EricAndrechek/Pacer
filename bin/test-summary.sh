#!/bin/bash
# What `make test` shows of its log: one line per test run when all pass; when
# not, what each failure said and the name of every test that failed.
#
#   bin/test-summary.sh <log> <swift test's exit status>
#   bin/test-summary.sh --self-test
#
# One `swift test` can hold several test runs (a FILTER that reaches two test
# targets does), each with its own "Test run with ..." line. Showing the log's
# last lines showed only the last of them, which two agents read as the rest of
# their filter having been skipped (#668).
#
# Lines are matched on their words, not on the mark before them: that is a ✘ on
# CI and an SF Symbols character on a Mac that has that font. Nor on where they
# start: a log line from the code under test can end up on the same line.
set -u
# Bytes, not characters: in a UTF-8 locale `sed` stops at the first invalid
# byte, and a test's output can hold one. What followed it, failures included,
# would not be shown.
export LC_ALL=C

issue='Test .* recorded an issue|error: -\['
failed='Test .* failed after [0-9.]+ seconds|Test Case .* failed \('
ran='Test run with [0-9]+ tests?|Executed [1-9][0-9]* tests?'
# A build that failed or a test process that died names no test: the compiler's
# and linker's errors, and SwiftPM's own lines (less the one per file of a
# failed batch).
error='^error: |:[0-9]+:[0-9]+: error: |^ld: |^clang: error: '
noise='error: -\[|^error: SwiftCompile|^ld: warning'
shown=40  # issues, not names: one broken helper can record hundreds

summary() {
  local log="$1" status="$2" runs issues names errors="" count
  # Without the compiler's colours, which sit inside "error: ".
  lines() { sed $'s/\033\\[[0-9;]*m//g' "$log" | grep -aE "$1"; }
  runs=$(lines "$ran")
  if [ "$status" -ne 0 ]; then
    issues=$(lines "$issue")
    names=$(lines "$failed" | grep -avE "$ran")
    errors=$(lines "$error" | grep -avE "$noise" | awk '!seen[$0]++' | cut -c1-300 | head -20)
    echo "--- failing tests (full log: $log)"
    if [ -n "$issues" ]; then
      count=$(wc -l <<<"$issues")
      head -"$shown" <<<"$issues"
      [ "$count" -le "$shown" ] || echo "    … and $((count - shown)) more issues in the log"
    fi
    [ -z "$names" ] || echo "$names"
    [ -z "$errors" ] || echo "$errors"
    echo "---"
  fi
  if [ -n "$runs" ]; then echo "$runs"
  # No run and no reason yet (a FILTER that matches nothing): the last lines say.
  elif [ -z "$errors" ]; then tail -3 "$log" | cut -c1-300; fi
}

self_test() {
  local rc=0 many out
  dir=$(mktemp -d "${TMPDIR:-/tmp}/test-summary.XXXXXX") || exit 1
  trap 'rm -rf "$dir"' EXIT
  expect() {  # name, status, expected output; the log is on stdin
    local got
    cat > "$dir/log"
    got=$(summary "$dir/log" "$2" | sed "s|$dir/||")
    if [ "$got" = "$3" ]; then echo "ok   $1"
    else echo "FAIL $1"; diff <(echo "$3") <(echo "$got") | sed 's/^/     /'; rc=1; fi
  }

  expect "two runs that pass: both summaries, nothing else" 0 \
'✔ Test run with 256 tests in 17 suites passed after 4.1 seconds.
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.' <<'LOG'
✔ Test "a" passed after 0.1 seconds.
✔ Test run with 256 tests in 17 suites passed after 4.1 seconds.
[1/1] Building
✔ Test "b failed after a while" passed after 0.1 seconds.
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.
LOG

  expect "a failure in the first run: named, with both summaries" 1 \
'--- failing tests (full log: log)
✘ Test "each mode" recorded an issue at A.swift:2:1: Expectation failed: x == y
✘ Test "each mode" failed after 4.6 seconds with 1 issue.
---
✘ Test run with 2 tests in 1 suite failed after 4.7 seconds with 1 issue.
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.' <<'LOG'
✘ Test "each mode" recorded an issue at A.swift:2:1: Expectation failed: x == y
↳ a comment
CoreData: error: a store under test, not a failure
✘ Test "each mode" failed after 4.6 seconds with 1 issue.
✘ Suite "Modes" failed after 4.6 seconds with 1 issue.
✘ Test run with 2 tests in 1 suite failed after 4.7 seconds with 1 issue.
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.
LOG

  expect "the Mac's marks, and a log line run into a result" 1 \
'--- failing tests (full log: log)
􀢄  Test aTick() recorded an issue at B.swift:7:3: Expectation failed: false
2026-01-01T00:00:00.000Z [Arena] budget􀢄  Test aTick() failed after 0.1 seconds with 1 issue.
---
􀢄  Test run with 1 test in 1 suite failed after 0.1 seconds with 1 issue.' <<'LOG'
􀢄  Test aTick() recorded an issue at B.swift:7:3: Expectation failed: false
2026-01-01T00:00:00.000Z [Arena] budget􀢄  Test aTick() failed after 0.1 seconds with 1 issue.
􀢄  Test run with 1 test in 1 suite failed after 0.1 seconds with 1 issue.
LOG

  for i in $(seq 1 60); do
    echo "✘ Test t$i() recorded an issue at C.swift:$i:1: Expectation failed: false"
    echo "✘ Test t$i() failed after 0.1 seconds with 1 issue."
  done > "$dir/many"
  echo "✘ Test run with 60 tests in 1 suite failed after 0.1 seconds with 60 issues." >> "$dir/many"
  out=$(summary "$dir/many" 1)
  many="$(grep -c 't[0-9]*() failed after' <<<"$out") names, $(grep -c 'recorded an issue' <<<"$out") issues,$(grep 'more issues' <<<"$out")"
  if [ "$many" = "60 names, 40 issues,    … and 20 more issues in the log" ]; then
    echo "ok   sixty failures: every name, forty issues"
  else echo "FAIL sixty failures: every name, forty issues ($many)"; rc=1; fi

  expect "a build that fails: each error once, without its colours" 1 \
'--- failing tests (full log: log)
/x/A.swift:3:1: error: cannot find z in scope
error: Build failed
---' < <(printf '%b\n' '[1/3] Compiling' 'error: SwiftCompile normal arm64 /x/A.swift failed' \
    '/x/A.swift:3:1: \033[1;31merror: \033[1;39mcannot find z in scope\033[0;0m' \
    '    |      `- \033[1;31merror: \033[1;39mcannot find z in scope\033[0;0m' 'error: Build failed' 'error: Build failed')

  expect "a link that fails: the linker's lines" 1 \
'--- failing tests (full log: log)
ld: symbol(s) not found for architecture arm64
clang: error: linker command failed with exit code 1
error: fatalError
---' <<'LOG'
[3/4] Linking PacerCorePackageTests
ld: symbol(s) not found for architecture arm64
clang: error: linker command failed with exit code 1
error: fatalError
LOG

  expect "an invalid byte in the output hides nothing after it" 1 \
"$(printf -- '--- failing tests (full log: log)\n✘ Test b() failed after 0.1 seconds with 1 issue.\n---\n✔ Test run with 2 tests in 1 suite passed after 0.1 seconds.\n✘ Test run with 1 test in 1 suite failed after 0.1 seconds with 1 issue.')" \
    < <(printf '✔ Test run with 2 tests in 1 suite passed after 0.1 seconds.\nraw \377 byte\n✘ Test b() failed after 0.1 seconds with 1 issue.\n✘ Test run with 1 test in 1 suite failed after 0.1 seconds with 1 issue.\n')

  expect "a test process that dies: said, though no test failed" 1 \
'--- failing tests (full log: log)
error: Exited with unexpected signal code 11
---
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.' <<'LOG'
◇ Test a() started.
error: Exited with unexpected signal code 11
✔ Test run with 9 tests in 1 suite passed after 0.2 seconds.
LOG

  expect "a filter that matches nothing: the last lines" 0 'Build complete!
warning: No matching test cases were run' <<'LOG'
Build complete!
warning: No matching test cases were run
LOG

  expect "a failure that says nothing known: the last lines" 1 '--- failing tests (full log: log)
---
killed' <<'LOG'
killed
LOG
  return $rc
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# -eq 2 ] || { echo "usage: $0 <log> <status> | --self-test" >&2; exit 2; }
     summary "$1" "$2" ;;
esac
