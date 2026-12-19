#!/bin/sh
# Installs Pacer on Linux, for you alone, without root:
#
#   curl -fsSL https://pacer.andrechek.com/install.sh | sh
#   curl -fsSL https://pacer.andrechek.com/install.sh | sh -s -- --uninstall
#
# It puts one program at ~/.local/bin/pacer and a note that it did so in Pacer's
# data folder, ~/.local/share/pacer. It changes nothing else: no shell startup
# file, no service, no Claude Code settings. Running it again updates Pacer. What
# `pacer setup` changes it shows first, and --uninstall has it taken back.
#
# What you trust: that this script and the list of versions really come from
# pacer.andrechek.com, which HTTPS says. The program itself is stored elsewhere and
# is checked against the size and SHA-256 in that list. The list is also signed, but
# a shell cannot check that, and whoever could change the list there could change
# this script too. From then on the program checks every update itself, by Pacer's
# two signing keys, and no longer trusts the site. To check the first one by hand:
# core/docs/update-feed.md in https://github.com/EricAndrechek/Pacer
#
# Everything is in functions, and the last line starts them, so a connection that
# breaks while this is being piped into sh has run nothing.

set -eu

say() { printf '%s\n' "$*"; }

fail() {
  printf 'pacer: %s\n' "$*" >&2
  exit 1
}

has() { command -v "$1" >/dev/null 2>&1; }

# download ADDRESS FILE BYTES: never writes much more than BYTES, whatever is sent.
download() (
  ulimit -f $(($3 / 512 + 2))
  if has curl; then
    curl --proto '=https' -fsSL --retry 2 --connect-timeout 20 --max-time 900 -o "$2" "$1"
  elif has wget; then
    wget -q -t 3 -T 30 -O "$2" "$1"
  else
    fail 'this needs curl or wget'
  fi
)

sha256() { sha256sum <"$1" | cut -d ' ' -f 1; }

# Which of the builds this machine runs. They need nothing from the system, so it
# does not matter which Linux this is.
this_machine() {
  case "$(uname -s)" in
    Linux) ;;
    Darwin) fail 'on a Mac, get the app: https://pacer.andrechek.com' ;;
    *) fail 'this is for Linux (on Windows, inside WSL)' ;;
  esac
  case "$(uname -m)" in
    x86_64 | amd64) say linux-x86_64 ;;
    aarch64 | arm64) say linux-aarch64 ;;
    *) fail "there is no Pacer for $(uname -m) yet" ;;
  esac
}

# newest FEED TARGET: "version address size sha256" of the newest release that was
# not pulled. Without spaces and cut at every brace, the feed is one line for each
# release, one for each build's name and one for its contents.
newest() {
  # shellcheck disable=SC2020 # two characters, each to become a line end
  sed '1,/^$/d' "$1" | tr -d ' \t\r\n' | tr '{}' '\n\n' | awk -v name="\"$2\":" '
    function field(key) {
      if (!match($0, "\"" key "\":\"?[^\",]*")) return ""
      value = substr($0, RSTART, RLENGTH)
      sub("^\"" key "\":\"?", "", value)
      return value
    }
    /"version":/ { version = field("version"); pulled = /"pulled":true/ }
    wanted && !pulled { print version, field("url"), field("size"), field("sha256"); exit }
    { wanted = ($0 == name || $0 == "," name) }'
}

# The second word of "pacer 1.2.3", or nothing.
version_of() { "$1" --version </dev/null 2>/dev/null | awk 'NR == 1 && $1 == "pacer" { print $2 }'; }

is_older() {
  [ "$1" != "$2" ] &&
    [ "$(printf '%s\n' "$1" "$2" | sort -t . -k 1,1n -k 2,2n -k 3,3n | head -n 1)" = "$1" ]
}

# What lies at ~/.local/bin/pacer is replaced or removed only if this script put it
# there: the note names it, and it is a file of its own.
is_ours() { [ -f "$program" ] && [ ! -L "$program" ] && [ "$(cat "$note" 2>/dev/null)" = "$program" ]; }

# Whether the file is byte for byte one of the builds the list names, which only Pacer
# publishes: the note in the data folder is gone when somebody deleted that folder to start
# afresh, and the program is still ours. Another program that calls itself pacer is not in
# the list, and nothing but the hash is looked at.
is_a_release() {
  [ -f "$program" ] && [ ! -L "$program" ] || return 1
  have=$(sha256 "$program")
  # shellcheck disable=SC2020 # two characters, each to become a line end
  sed '1,/^$/d' "$1" | tr -d ' \t\r\n' | tr '{}' '\n\n' | grep -q "\"sha256\":\"$have\""
}

install_pacer() {
  target=$(this_machine)
  has sha256sum || fail 'this needs sha256sum'
  mkdir -p "$bin"
  rm -rf "$bin"/.pacer-install-??????  # of a run that was killed
  work=$(mktemp -d "$bin/.pacer-install-XXXXXX") || fail "cannot write in $bin"
  # The program is made in there, beside its place, so that the last step is one
  # rename. Whatever goes wrong before that, only this folder has to go.
  trap 'rm -rf "$work"' EXIT
  trap 'exit 1' HUP INT TERM

  download "$feed" "$work/feed" 262144 || fail "downloading $feed failed"
  if [ -e "$program" ] || [ -L "$program" ]; then
    is_ours || is_a_release "$work/feed" || fail "$program was not put there by this script. Remove it first."
  fi
  # What Pacer keeps in it is for this person alone. One that an older script made with the
  # usual mode is narrowed; another user's is left to its owner.
  mkdir -p -m 700 "$data" || fail "cannot make $data"
  [ ! -O "$data" ] || chmod 700 "$data" || fail "cannot change $data"
  # shellcheck disable=SC2046 # four words, none of which can have a space in it
  set -- $(newest "$work/feed" "$target")
  [ $# -eq 4 ] || fail "there is no release for $target in $feed"
  version=$1 address=$2 size=$3 hash=$4
  case "$version" in *[!0-9.]*) fail "$feed cannot be read" ;; esac
  case "$size" in *[!0-9]*) fail "$feed cannot be read" ;; esac
  case "$address" in https://*) ;; *) fail "$feed cannot be read" ;; esac

  before=
  if [ -f "$program" ]; then
    before=$(version_of "$program") || before=
    if [ "$before" = "$version" ] || { [ -n "$before" ] && is_older "$version" "$before"; }; then
      say "Pacer $before is installed already, and there is nothing newer."
      return
    fi
  fi

  download "$address" "$work/pacer" "$size" || fail "downloading Pacer $version failed"
  [ "$(wc -c <"$work/pacer" | tr -d ' ')" = "$size" ] && [ "$(sha256 "$work/pacer")" = "$hash" ] ||
    fail 'what was downloaded is not what Pacer released. Nothing was installed.'
  chmod 755 "$work/pacer"
  [ "$(version_of "$work/pacer")" = "$version" ] ||
    fail "Pacer $version does not run on this machine. Nothing was installed."

  printf '%s\n' "$program" >"$work/note"
  mv -f "$work/note" "$note" || fail "cannot write in $data"
  mv -f "$work/pacer" "$program" || fail "cannot write $program"

  say "Pacer $version is installed at $program${before:+ (it was $before)}."
  # What becomes of a daemon that runs, and whether Pacer updates itself from now on. Only
  # the program knows what was set, and whether there is a daemon to do it.
  "$program" update --finish </dev/null 2>/dev/null || :
  case ":$PATH:" in
    *":$bin:"*)
      found=$(command -v pacer || :)
      [ "$found" = "$program" ] || say "But 'pacer' starts $found, which comes first in your PATH."
      next=pacer
      ;;
    *)
      say "$bin is not in your PATH. To add it, put this in your shell's startup file:"
      # shellcheck disable=SC2016 # the dollar signs are for that file
      say '  export PATH="$HOME/.local/bin:$PATH"'
      next=$program
      ;;
  esac
  [ -n "$before" ] || say "Next: $next setup"
}

uninstall_pacer() {
  if ! is_ours; then
    [ ! -e "$program" ] || fail "$program was not put there by this script, so it stays."
    rm -f "$note" # of an installation that was killed
    say 'Pacer is not installed.'
    return
  fi
  # The program has to do this itself, while there is one.
  setup=${PACER_DATA_DIR:-$data}/setup.json
  if [ -f "$setup" ]; then
    "$program" setup --remove --yes || :
    [ ! -f "$setup" ] || fail "Pacer stays, or Claude Code and systemd would go on looking for it."
  fi
  rm -f "$program" "$note"
  say "Removed $program."
  # Only if there is nothing in it.
  rmdir "$data" 2>/dev/null || say "Your history is still in $data."
}

main() {
  [ -n "${HOME:-}" ] && [ -d "$HOME" ] || fail 'HOME is not set to a folder'
  # shellcheck disable=SC2012 # `stat` is not the same everywhere, this is
  if [ "$(id -u)" = 0 ] && [ "$(ls -ldn "$HOME" | awk '{ print $3 }')" != 0 ]; then
    fail "run this without sudo: what it writes in $HOME would belong to root"
  fi
  bin=$HOME/.local/bin
  program=$bin/pacer
  data=${XDG_DATA_HOME:-$HOME/.local/share}/pacer
  note=$data/installed-by-script
  # Another channel, or a copy of your own.
  feed=${PACER_FEED:-https://pacer.andrechek.com/updates/stable.feed}
  case "${1:-}" in
    '') install_pacer ;;
    --uninstall) uninstall_pacer ;;
    *) fail "there is no option $1; only --uninstall" ;;
  esac
}

# In braces, so that half of this line is not a command either.
{ main "$@"; }
