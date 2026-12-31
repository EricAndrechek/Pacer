#!/bin/sh
# Builds the Linux program the way it is released: static, with everything it needs
# inside, so one file runs on every Linux.
#
#   core/install/build.sh linux-x86_64 FOLDER
#   core/install/build.sh linux-aarch64 FOLDER
#
# It runs in one exact container image (compiler, C compiler and musl), with the
# source at one path and the versions in Cargo.lock, so the same commit gives the same
# bytes on any machine. Nothing else on the machine is used but Docker.
#
#   CORE_RELEASE_CARGO  what to build. Without it, the stand-in that the tests here use
#                       until `pacer` can update itself.
#   PACER_VERSION       what the stand-in calls itself
#   PACER_SENTRY_DSN, PACER_POSTHOG_TOKEN, PACER_POSTHOG_HOST
#                       where it sends crash reports and usage data to. They are in the
#                       program for anybody to read, and part of what makes its bytes.
#                       Without them it has nowhere to send anything to, and says so.
#   CORE_RELEASE_TRIAL  anything: a program that listens to the PACER_TEST_… variables,
#                       for the tests here. Never one that anybody gets.
#   CORE_RELEASE_CACHE  a folder to keep the compiled crates in, for trying things out
set -eu

image=rust:1.100.1-alpine3.23@sha256:226a19bf7e90a828425ed382f5cba449b855835b79499e7417db928b7732ba67
what=${CORE_RELEASE_CARGO:---package pacer-update --example stand_in --features self-update}

case "$1" in
  linux-x86_64) platform=linux/amd64 triple=x86_64-unknown-linux-musl ;;
  linux-aarch64) platform=linux/arm64 triple=aarch64-unknown-linux-musl ;;
  *) echo "build.sh: $1 is neither linux-x86_64 nor linux-aarch64" >&2 && exit 2 ;;
esac
mkdir -p "$2"
out=$(cd "$2" && pwd)
repo=$(cd "$(dirname "$0")/../.." && pwd)

# Only what the program is made of, because other people's build scripts see it all:
# the source, and the price lists, which are built in. Read-only: a build that changed
# its own source would not be the source's build.
set -- --rm --platform "$platform" -v "$repo/core:/src/core:ro" \
  -v "$repo/site/public:/src/site/public:ro" -v "$out:/out"
if [ -n "${CORE_RELEASE_CACHE:-}" ]; then
  mkdir -p "$CORE_RELEASE_CACHE"
  set -- "$@" -v "$CORE_RELEASE_CACHE:/build"
fi

if [ -n "${CORE_RELEASE_TRIAL:-}" ]; then
  set -- "$@" -e RUSTFLAGS="--cfg pacer_trial"
fi

# RUSTUP_TOOLCHAIN: the image's own compiler, not a download of what
# rust-toolchain.toml lists beside it (clippy, WebAssembly).
docker run "$@" \
  -e RUSTUP_TOOLCHAIN="1.100.1-$triple" -e CARGO_TARGET_DIR=/build -e CARGO_INCREMENTAL=0 \
  -e PACER_VERSION="${PACER_VERSION:-}" -e WHAT="$what" -e TRIPLE="$triple" \
  -e OWNER="$(id -u):$(id -g)" -e PACER_SENTRY_DSN="${PACER_SENTRY_DSN:-}" \
  -e PACER_POSTHOG_TOKEN="${PACER_POSTHOG_TOKEN:-}" \
  -e PACER_POSTHOG_HOST="${PACER_POSTHOG_HOST:-}" \
  -w /src/core "$image" sh -euc '
    [ -n "$PACER_VERSION" ] || unset PACER_VERSION
    # The program for the statusline is inside the other one, which setup takes it out of.
    cargo build --profile statusline --locked --target "$TRIPLE" --package pacer-statusline
    export PACER_STATUSLINE_STEP="/build/$TRIPLE/statusline/pacer-statusline"
    # And the one that agents start for a gate, which setup writes beside it (core/docs/setup.md).
    cargo build --profile gate --locked --target "$TRIPLE" --package pacer-gate
    export PACER_GATE_PROGRAM="/build/$TRIPLE/gate/pacer-gate"
    # With its names, as there is one step more before they go.
    # shellcheck disable=SC2086 # several words
    CARGO_PROFILE_RELEASE_STRIP=debuginfo cargo build --release --locked --target "$TRIPLE" --message-format json-render-diagnostics $WHAT >/tmp/built
    # Where cargo put the one program it built.
    program=$(sed -n "s/.*\"executable\":\"\([^\"]*\)\".*/\1/p" /tmp/built)
    # `pacer` allocates with mimalloc, and on x86-64 every copy in it is its own routine
    # (crates/pacer/src/allocator.rs, crates/platform-native/src/copies.rs): one whose linker
    # took the C library for either is a third slower, and is not released.
    if [ "$(basename "$program")" = pacer ]; then
      nm --defined-only "$program" >/tmp/names
      grep -q " mi_free\$" /tmp/names || { echo "build.sh: pacer has no mimalloc in it" >&2; exit 1; }
      if [ "$TRIPLE" = x86_64-unknown-linux-musl ]; then
        awk "\$3 == \"memcpy\" || \$3 == \"memmove\" || \$3 == \"pacer_copy\" { names++; places[\$1] }
          END { for (place in places) n++; exit !(names == 3 && n == 1) }" /tmp/names ||
          { echo "build.sh: memcpy and memmove are not the copy of copies.rs" >&2; exit 1; }
      fi
    fi
    sh install/names.sh "$program" /out/pacer
    chmod 755 /out/pacer
    chown "$OWNER" /out/pacer
  '
ls -l "$out/pacer"
