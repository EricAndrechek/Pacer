# shellcheck shell=sh
# For the scripts that run inside a machine: what went well and what did not.
bad=0

ok() { printf '  ok    %s\n' "$1"; }
not_ok() {
  printf '  FAIL  %s: %s\n' "$1" "$2"
  # shellcheck disable=SC2034 # whoever reads this in ends with it
  bad=1
}

# expect WHAT TEXT COMMAND…: it says TEXT, whatever else it does.
expect() {
  what=$1 text=$2
  shift 2
  says=$("$@" 2>&1 </dev/null)
  case "$says" in *"$text"*) ok "$what" ;; *) not_ok "$what" "$says" ;; esac
}
