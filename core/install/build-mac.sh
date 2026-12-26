#!/bin/sh
# Builds the program for a Mac the way it is in Pacer.app: one file for Apple silicon and
# Intel, for macOS 15 and later.
#
#   core/install/build-mac.sh FOLDER                FOLDER/pacer and FOLDER/pacer-gate
#   core/install/build-mac.sh FOLDER native         the same for this Mac alone, in half the time
#   core/install/build-mac.sh FOLDER both release   as it is in a release of the app
#
# pacer-gate is what agents start for a gate and a status, beside the program wherever that is
# (core/docs/gate.md, "The small program"): it finds the program as `pacerd` or `pacer` in
# its own folder.
#
# It needs Xcode's command line tools and rustup (https://rustup.rs), which brings the
# compiler that rust-toolchain.toml names; a compiler from Homebrew builds for one kind of
# Mac only. What it makes is signed by nobody: whoever puts it into an app signs it there.
#
# Without the updater, as Sparkle replaces the whole app.
#
# In a release it tells us when it crashes and how it is used (core/docs/reports.md), and in no
# other build does it have an address to send anything to. So only the word `release` makes one,
# and whatever a shell has left from something else does not. With it, all of these are needed:
#
#   PACER_SENTRY_DSN, PACER_POSTHOG_TOKEN, PACER_POSTHOG_HOST
#                       where it sends to, as for Linux (build.sh)
#   PACER_APP_VERSION   the version of the app, which is another than this program's
set -eu

# As MACOSX_DEPLOYMENT_TARGET in project.yml. The C in here (SQLite, TLS) goes by it too.
export MACOSX_DEPLOYMENT_TARGET=15.0
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
told="PACER_SENTRY_DSN PACER_POSTHOG_TOKEN PACER_POSTHOG_HOST PACER_APP_VERSION"
# shellcheck disable=SC2086 # several words
case "${3:-}" in
  release)
    for name in $told; do
      [ -n "$(printenv "$name")" ] || { echo "build-mac.sh: a release needs $name" >&2 && exit 2; }
    done
    ;;
  "") unset $told ;;
  *) echo "build-mac.sh: $3 is not release" >&2 && exit 2 ;;
esac

case "${2:-both}" in
  both) archs="arm64 x86_64" ;;
  native) archs=$(uname -m) ;;
  *) echo "build-mac.sh: $2 is not native" >&2 && exit 2 ;;
esac
mkdir -p "$1"
out=$(cd "$1" && pwd)
# The folder where rustup looks for rust-toolchain.toml.
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-$PWD/target}

rustup=$(command -v rustup || echo "$HOME/.cargo/bin/rustup")
if [ ! -x "$rustup" ]; then
  echo "build-mac.sh: this needs rustup: https://rustup.rs" >&2
  exit 1
fi

triple() {
  case "$1" in arm64) echo aarch64-apple-darwin ;; *) echo "$1-apple-darwin" ;; esac
}
for arch in $archs; do
  "$rustup" target list --installed | grep -qx "$(triple "$arch")" ||
    "$rustup" target add "$(triple "$arch")"
done
# Its own cargo and rustc, whatever others come first on PATH.
PATH=$(dirname "$("$rustup" which cargo)"):$PATH
export PATH
# What takes the names out of the finished program looks for the compiler's libraries where
# rustup does not put them. Without them there is only a warning, and a larger program.
DYLD_FALLBACK_LIBRARY_PATH=$(rustc --print sysroot)/lib
export DYLD_FALLBACK_LIBRARY_PATH

# PROFILE PACKAGE FILE: the program of PACKAGE for each of $archs, in one FILE. One that is
# the same already stays, or whatever has it inside would be built again.
build() {
  profile=$1 name=$2 file=$3
  # Both at once: most of the time goes into a last step that uses one core.
  set --
  for arch in $archs; do set -- "$@" --target "$(triple "$arch")"; done
  cargo build --locked --profile "$profile" --package "$name" --bin "$name" "$@"
  set --
  for arch in $archs; do set -- "$@" "$target/$(triple "$arch")/$profile/$name"; done
  mkdir -p "$(dirname "$file")"
  lipo -create "$@" -output "$file.new"
  if cmp -s "$file.new" "$file"; then rm "$file.new"; else mv "$file.new" "$file"; fi
}

# The program for the statusline is inside the other one, which setup takes it out of.
step=$target/mac/pacer-statusline
build statusline pacer-statusline "$step"
export PACER_STATUSLINE_STEP="$step"
# Without names but those of Pacer's own functions, and of what ends a program that went wrong:
# a crash report says by them where it was (core/docs/reports.md). By the linker, as a Mac has
# no tool that takes out some names, which is what names.sh does for Linux. It knows no more
# than stars, so there are a few of other people's functions too. All are 1 MB.
names=$target/mac/names
cat >"$names" <<'EOF'
__R*_5pacer*
__R*_pacer_*
__R*9panicking*
__R*8rust_oom*
EOF
# By the environment, as `cargo rustc` takes such a word for one kind of Mac only.
CARGO_ENCODED_RUSTFLAGS="-Clink-arg=-Wl,-non_global_symbols_no_strip_list,$names" \
  CARGO_PROFILE_RELEASE_STRIP=none \
  build release pacer "$out/pacer"
# Without the standard library, as the statusline step, and without names: there is nothing in it
# to crash.
build gate pacer-gate "$out/pacer-gate"

# What would show only on somebody else's Mac.
wrong() {
  echo "build-mac.sh: $1" >&2
  exit 1
}
for file in "$out/pacer" "$out/pacer-gate"; do
  for arch in $archs; do
    lipo "$file" -verify_arch "$arch" || wrong "there is nothing for $arch in $file"
    oldest=$(vtool -arch "$arch" -show-build "$file" | awk '$1 == "minos" { print $2 }')
    [ "$oldest" = "$MACOSX_DEPLOYMENT_TARGET" ] || wrong "for $arch $file needs macOS $oldest"
    # Anything else is a file that only the Mac it was built on has.
    foreign=$(otool -arch "$arch" -L "$file" | grep -E '^[[:space:]]' |
      grep -vE '^[[:space:]]+(/usr/lib/|/System/Library/)' || true)
    [ -z "$foreign" ] || wrong "for $arch $file needs$foreign"
  done
done
for arch in $archs; do
  nm -arch "$arch" "$out/pacer" | grep -q '_5pacer4main$' || wrong "for $arch it has no names"
done
ls -l "$out/pacer" "$out/pacer-gate"
