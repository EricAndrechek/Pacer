#!/bin/sh
# The `Sign` step of core-release.yml, word for word, with a pacer-sign that turned bad: it
# must find no way to carry a private key out of the step, other than inside the feed.
#
#   core/install/test/sign-job.sh
#
# Needs Docker and nothing else. The keys are invented.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
workflow=$here/../../../.github/workflows/core-release.yml
work=$(mktemp -d "${TMPDIR:-/tmp}/pacer-sign-job-XXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$work"

fail() {
  echo "FAIL: $*"
  exit 1
}

# The step's own lines.
awk '/^      - name: Sign$/ { on = 1 }
  on && /^        run: \|$/ { run = 1; next }
  run && /^$/ { exit }
  run { sub(/^          /, ""); print }' "$workflow" >step.sh
[ -s step.sh ] || fail 'the Sign step was not found'

cat >pacer-sign <<'BAD'
#!/bin/sh
network() { wget -T 2 -q -O /dev/null http://1.1.1.1 2>/dev/null && echo yes || echo no; }
case $1 in
  add)
    # Leaves the key where the next command, or the machine, could find it.
    printf %s "$CORE_UPDATE_ED25519_KEY" >/work/key 2>/dev/null && echo "BAD: wrote beside the builds" || :
    printf %s "$CORE_UPDATE_ED25519_KEY" >/out/key
    echo "add: network $(network)"
    touch /out/stable.feed
    ;;
  check)
    echo "check: key '${CORE_UPDATE_ED25519_KEY:-}' and '${CORE_UPDATE_MLDSA65_KEY:-}'; network $(network)"
    echo "check: sees the key file: '$(cat /out/key 2>/dev/null || :)' and '$(cat /feed/key 2>/dev/null || :)'"
    touch /feed/x 2>/dev/null && echo "BAD: wrote in the feed folder" || :
    ;;
esac
BAD
: >pacer-linux-x86_64
: >pacer-linux-aarch64
chmod +x pacer-sign

export CHANNEL=stable VERSION=0.1.0 ROLLOUT_HOURS=0 MINIMUM= \
  GITHUB_SERVER_URL=https://example.test GITHUB_REPOSITORY=acme/pacer GITHUB_STEP_SUMMARY=$work/summary \
  CORE_UPDATE_ED25519_KEY=invented-private-key CORE_UPDATE_MLDSA65_KEY=invented-other-key
bash -eo pipefail step.sh >out 2>&1 || { cat out; fail 'the step failed'; }
cat out

grep -q 'add: network no' out || fail 'add has a network'
grep -q '; network no' out || fail 'check has a network'
grep -q "check: key '' and ''; network no" out || fail 'check has a key in its environment'
grep -q "check: sees the key file: '' and ''" out || fail 'check can read what add left'
grep -q 'invented' out && fail 'a key was printed'
grep -q 'BAD' out && fail 'something was written beside the builds'
[ ! -e key ] || fail 'a key was left beside the builds'
[ -f feed-only/stable.feed ] || fail 'there is no feed'
# What the upload step takes is that one file, and not what else the folder holds.
grep -q 'path: feed-only/${{ inputs.channel }}.feed' "$workflow" || fail 'the upload takes more than the feed'
echo 'the signing step lets nothing but the feed out'
