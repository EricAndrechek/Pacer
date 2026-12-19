#!/bin/sh
# Builds the program for a Mac the way it is in Pacer.app: one file for Apple silicon and
# Intel, for macOS 15 and later.
#
#   core/install/build-mac.sh FOLDER          FOLDER/pacer
#   core/install/build-mac.sh FOLDER native   the same for this Mac alone, in half the time
#
# It needs Xcode's command line tools and rustup (https://rustup.rs), which brings the
# compiler that rust-toolchain.toml names; a compiler from Homebrew builds for one kind of
# Mac only. What it makes is signed by nobody: whoever puts it into an app signs it there.
#
# Without the updater, as Sparkle replaces the whole app, and without an address to send
# anything to, as the app is the one that tells us things. So it is not built as a release
# for Linux is, whatever the shell has set.
set -eu

# As MACOSX_DEPLOYMENT_TARGET in project.yml. The C in here (SQLite, TLS) goes by it too.
export MACOSX_DEPLOYMENT_TARGET=15.0
unset PACER_SENTRY_DSN PACER_POSTHOG_TOKEN PACER_POSTHOG_HOST RUSTFLAGS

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
build release pacer "$out/pacer"

# What would show only on somebody else's Mac.
wrong() {
  echo "build-mac.sh: $1" >&2
  exit 1
}
for arch in $archs; do
  lipo "$out/pacer" -verify_arch "$arch" || wrong "there is nothing for $arch in it"
  oldest=$(vtool -arch "$arch" -show-build "$out/pacer" | awk '$1 == "minos" { print $2 }')
  [ "$oldest" = "$MACOSX_DEPLOYMENT_TARGET" ] || wrong "for $arch it needs macOS $oldest"
  # Anything else is a file that only the Mac it was built on has.
  foreign=$(otool -arch "$arch" -L "$out/pacer" | grep -E '^[[:space:]]' |
    grep -vE '^[[:space:]]+(/usr/lib/|/System/Library/)' || true)
  [ -z "$foreign" ] || wrong "for $arch it needs$foreign"
done
ls -l "$out/pacer"
