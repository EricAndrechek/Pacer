#!/bin/sh
#
# session-start.sh: the SessionStart hook of Pacer's Claude Code plugin. It
# puts pacing.md, the few always-on lines about pacing, into the context of
# every session, so an agent knows pacing exists before it decides anything.
#
# The copied skill gets this from a line the user pastes into CLAUDE.md
# (@~/.claude/skills/pacer/pacing.md). A plugin cannot be imported that way:
# its files live under a cache path that changes with every version. A
# SessionStart hook's plain stdout is added to the context instead (hooks.md,
# SessionStart; capped at 10,000 characters, and pacing.md is far below it).
root="${CLAUDE_PLUGIN_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)}"
config="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
note="$root/pacer/pacing.md"
[ -f "$note" ] || exit 0

# While the copied skill is still installed and its pacing.md imported from
# the user's CLAUDE.md, that import already says this. Once is enough. An
# import can sit anywhere in a line, after a space (memory.md).
if [ -f "$config/skills/pacer/pacing.md" ] &&
   grep -qsE '(^|[[:space:]])@[^[:space:]]*skills/pacer/pacing\.md' "$config/CLAUDE.md"; then
  exit 0
fi

# The leading comment is about that import, and the command it names is the
# copied skill's. Point it at this plugin's own.
sed -e '/^<!--/,/-->/d' -e "s|~/\.claude/skills/pacer/pacer|$root/pacer/pacer|g" "$note"
