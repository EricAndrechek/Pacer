#!/bin/sh
#
# pre-tool-pause.sh: the PreToolUse hook of Pacer's Claude Code plugin. Off
# unless PACER_TOOL_GATE=1 is in the session's environment (exported before
# `claude` starts, or a settings file's "env").
#
# Why it exists: the gate is pull-only, and a session gates once per wave,
# not per turn. Seven sessions on one login at about +31%/h filled it between
# two gates, and most met the hard limit mid-turn with nothing saved. A hook is
# the one thing that runs inside a turn already under way: once this session's
# login is past its safe limit (the gate's own PAUSE), it refuses tool calls
# with a reason that tells the agent to checkpoint and wait.
#
# What it refuses, while paused: every tool call except what saving work, and
# reporting it and finishing, need.
#   allowed: Read, Write, Edit, MultiEdit, NotebookEdit, TodoWrite; the
#            read-only searches (Grep, Glob, LS); what a session or subagent
#            reports and finishes with (SubagentHandback, SendMessage,
#            AskUserQuestion, ExitPlanMode, TaskStop); and Bash commands whose
#            first word (after `cd <dir> &&` and VAR=value prefixes) is git,
#            gh or pacer: commit, push, dispatching CI that runs while the
#            session waits (pacing.md says to), `pacer wait`.
#   refused: everything else, Agent and Task included.
# Not only Agent and Task: a tool call costs nothing against the limit, the
# model turn that reads its result does, and every tool call is followed by
# one. The sessions that ran into the limit were mid-turn in ordinary tool
# calls, not spawning subagents. Read stays allowed because Edit needs it.
#
# It never refuses when Pacer gives no signal (exit 2, or 4: not installed,
# not running, misconfigured), on any error of its own, or when it cannot
# tell what the call is. Every such path ends in `exit 0` with no output,
# which Claude Code reads as "no decision".
#
# What it tells a refused session: checkpoint, then a plain `pacer wait` in the
# background. Not `--through-next-pause`: started when room is already back (a
# switch landed, the window reset), that one waits for the NEXT pause to begin
# and end, and the session sits stopped with room. A plain wait exits at once
# then, and otherwise when this pause ends. A `pacer` command run while refusing
# drops the cached verdict, so the call after that `wait` is judged afresh, not
# refused for up to 10 seconds more by the pause it just outwaited.
#
# It judges as the session's own gate does: the cap, margin and eta of the
# session's last verdict (state-session-<id>.json), when it records them, are
# passed on; otherwise the defaults, the safe limit. So it never refuses a
# session that the `pacer wait` it names would let straight back to work.
#
# Cost: one check per session per 10 seconds. The verdict is cached in
# ~/.claude/pace/tool-gate-session-<first 8 of the session id>.cache; a hit is
# that file and the clock, no `pacer`. A miss runs `pacer gate` on its own
# state file beside it (never the session's own verdict, which this must not
# rewrite), under a lock, so a burst of parallel tool calls costs one gate.
# Those gates are not written to the CLI's run log (PACER_RUN_LOG=skip).
#
# Every exit before the input is read drains it first: Claude Code writes the
# whole call to the hook's stdin (a Write's content included), and a hook that
# exits without reading it can leave that write failing with EPIPE.
[ "${PACER_TOOL_GATE:-}" = 1 ] || { cat >/dev/null 2>&1; exit 0; }

case $0 in */*) here=${0%/*} ;; *) here=. ;; esac
root=${CLAUDE_PLUGIN_ROOT:-$(CDPATH='' cd -- "$here/.." 2>/dev/null && pwd)}
[ -n "$root" ] || { cat >/dev/null 2>&1; exit 0; }
pacer="$root/pacer/pacer"
[ -n "${HOME:-}" ] || { cat >/dev/null 2>&1; exit 0; }
dir="$HOME/.claude/pace"
fresh=10

# field FILE KEY: the latest verdict's KEY in a state file `pacer gate` wrote
# (one key per line, the latest verdict first), quotes and comma removed.
field() {
  while IFS= read -r line; do
    case $line in
      '  "verdicts"'*) return 1 ;;
      *"\"$2\": "*)
        v=${line#*\"$2\": }; v=${v%,}; v=${v#\"}; v=${v%\"}
        printf '%s' "$v"; return 0 ;;
    esac
  done <"$1"
  return 1
}

at= verdict= reason=
# read_cache: the cached verdict, `at` empty when there is none to trust.
read_cache() {
  at= verdict= reason=
  [ -f "$cache" ] || return 0
  { IFS= read -r at; IFS= read -r verdict; IFS= read -r reason; } <"$cache" 2>/dev/null
  case $at in ''|*[!0-9]*) at= ;; esac
}
# age_under SECONDS: the cache was written within that long.
age_under() { [ -n "$at" ] && [ $((now - at)) -ge 0 ] && [ $((now - at)) -lt "$1" ]; }

# refresh SESSION: ask Pacer, and write the cache. Runs under the lock.
refresh() {
  session=$1
  state="${cache%.cache}.json"
  # The session's own gate settings, read from its verdict file the way
  # `field` reads any: a few dozen lines, on a miss only. Anything that is not
  # a plain number is left out, so a file someone edited cannot make the gate
  # exit on a bad flag (that would be no signal, so no refusals at all).
  set --
  name=${cache##*/}; name=${name#tool-gate-session-}
  own="${cache%/*}/state-session-${name%.cache}.json"
  if [ -f "$own" ]; then
    v=$(field "$own" cap 2>/dev/null) || v=
    case $v in ''|.*|*.|*[!0-9.]*|*.*.*) ;; *) set -- "$@" --cap "$v" ;; esac
    v=$(field "$own" margin 2>/dev/null) || v=
    case $v in ''|0|*[!0-9]*) ;; *) set -- "$@" --margin "$v" ;; esac
    v=$(field "$own" eta 2>/dev/null) || v=
    case $v in ''|0|*[!0-9]*) ;; *) set -- "$@" --eta "$v" ;; esac
  fi
  # PACER_RUN_LOG=skip: not written to the CLI's run log. Up to six gates a
  # minute per session would fill its 512 KB within hours and trim away the
  # runs it is there to count.
  out=$(CLAUDE_CODE_SESSION_ID=$session PACER_RUN_LOG=skip "$pacer" gate --state "$state" --retries 1 "$@" 2>/dev/null)
  code=$?
  verdict=none reason=
  case $code in
    0) verdict=go ;;
    10)
      verdict=deny
      label=$(field "$state" tripWindow 2>/dev/null) || label=
      pct=$(field "$state" usedPercent 2>/dev/null) || pct=
      limit=$(field "$state" tripLimit 2>/dev/null) || limit=
      [ "$pct" = null ] && pct=
      [ "$limit" = null ] && limit=
      [ -n "$label" ] || label="a window"
      # Numbers only where the gate printed numbers: in gate-only pacing (a
      # session's default) its PAUSE line has none, and neither does this.
      case $out in
        *[0-9]%*) if [ -n "$pct" ] && [ -n "$limit" ]; then said="$label at $pct% (safe limit $limit%)"
                  else said="$label is at its limit"; fi ;;
        *) said="$label is at its limit" ;;
      esac
      reason="Pacer: $said on this session's login. Checkpoint your work now, then run \`$pacer wait\` in the background and stop until it exits (at once if there is room again). Until then only saving work runs: Read, Write, Edit, Bash commands that start with git, gh or pacer, and reporting back (SendMessage, SubagentHandback, AskUserQuestion)."
      reason=$(printf '%s' "$reason" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g') || return 0 ;;
  esac
  now=$(date +%s) || return 0
  tmp="$cache.$$"
  printf '%s\n%s\n%s\n' "$now" "$verdict" "$reason" >"$tmp" 2>/dev/null && mv -f "$tmp" "$cache" 2>/dev/null
  rm -f "$tmp" 2>/dev/null
  return 0
}

if [ "${1:-}" = --refresh ]; then
  # Under the lock: another hook may have refreshed while this one waited.
  cache=$3
  now=$(date +%s) || exit 0
  read_cache
  age_under "$fresh" || refresh "$2"
  exit 0
fi

input=$(cat 2>/dev/null) || exit 0

# A string field of the hook's input, by parameter expansion: no process.
# Claude Code writes compact JSON; a space after the colon is read too.
str() {
  case $input in
    *"\"$1\":\""*) v=${input#*\"$1\":\"} ;;
    *"\"$1\": \""*) v=${input#*\"$1\": \"} ;;
    *) return 1 ;;
  esac
  printf '%s' "${v%%\"*}"
}

sid=$(str session_id) || sid=${CLAUDE_CODE_SESSION_ID:-}
case $sid in ''|*[!A-Za-z0-9_-]*) exit 0 ;; esac
tag=$sid
[ ${#sid} -gt 8 ] && tag=${sid%"${sid#????????}"}
cache="$dir/tool-gate-session-$tag.cache"

now=$(date +%s) || exit 0
read_cache
if ! age_under "$fresh"; then
  mkdir -p "$dir" 2>/dev/null || exit 0
  if [ -x /usr/bin/lockf ]; then
    # One refresh at a time; the others wait briefly for its verdict.
    /usr/bin/lockf -s -t 0 "$cache.lock" /bin/sh "$0" --refresh "$sid" "$cache" </dev/null >/dev/null 2>&1 || {
      n=0
      while [ $n -lt 30 ]; do
        sleep 0.1
        now=$(date +%s) || exit 0
        read_cache
        age_under "$fresh" && break
        n=$((n + 1))
      done
    }
  else
    refresh "$sid"
  fi
  now=$(date +%s) || exit 0
  read_cache
  # A verdict that could not be refreshed is used for a minute, then not at all.
  age_under 60 || exit 0
fi

[ "$verdict" = deny ] && [ -n "$reason" ] || exit 0

# What the call is. Anything unreadable is allowed: never refuse on doubt.
tool=$(str tool_name) || exit 0
case $tool in
  Read|Write|Edit|MultiEdit|NotebookEdit|TodoWrite|Grep|Glob|LS) exit 0 ;;
  # Reporting back and finishing: a subagent's handback, a message to its
  # caller or a peer, a question to the user, leaving plan mode, stopping a
  # background task. Each ends or hands off work rather than starting more.
  SubagentHandback|SendMessage|AskUserQuestion|ExitPlanMode|TaskStop) exit 0 ;;
  Bash)
    cmd=$(printf '%s' "$input" | /usr/bin/plutil -extract tool_input.command raw -o - - 2>/dev/null) || exit 0
    # Space, tab and newline, built so no editor can strip them.
    nl='
'
    blank=" $(printf '\t')$nl"
    # A cooperative gate, not a sandbox: it judges the command's first word
    # only, after any `cd <dir> &&` (or `;`) and VAR=value prefixes, so
    # `git add -A && make test` runs and `make test && git commit` does not.
    # It is there to stop an agent that follows its instructions from working
    # on past the limit, not to contain one set on getting round it; a
    # command it cannot read is allowed.
    rest=$cmd
    while :; do
      rest=${rest#"${rest%%[!$blank]*}"}
      case $rest in
        cd[$blank]*)
          case $rest in
            *'&&'*) rest=${rest#*&&} ;;
            *';'*) rest=${rest#*;} ;;
            *) break ;;
          esac ;;
        [A-Za-z_]*=*)
          first=${rest%%[$blank]*}
          case $first in *=*) rest=${rest#"$first"} ;; *) break ;; esac ;;
        *) break ;;
      esac
    done
    case $rest in
      \"*) word=${rest#\"}; word=${word%%\"*} ;;
      \'*) word=${rest#\'}; word=${word%%\'*} ;;
      *) word=${rest%%[$blank;&|]*} ;;
    esac
    case $word in
      # gh: dispatch CI that runs during the wait, open the checkpoint's PR.
      git|*/git|gh|*/gh) exit 0 ;;
      # The session is asking Pacer (its `wait`, a gate): the next call is
      # judged afresh rather than from this pause's cached verdict.
      pacer|*/pacer) rm -f "$cache" 2>/dev/null; exit 0 ;;
    esac ;;
esac

printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$reason"
exit 0
