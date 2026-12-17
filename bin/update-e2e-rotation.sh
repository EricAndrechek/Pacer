#!/usr/bin/env bash
# update-e2e-rotation.sh — a rehearsal of rotating the EdDSA key that signs
# Pacer's updates, with a real Sparkle client and throwaway keys.
#
#   bin/update-e2e-rotation.sh                prints the plan and exits
#   bin/update-e2e-rotation.sh build <dir>    builds the test app once and makes
#                                             every variant, archive and delta
#                                             from it; launches nothing
#   bin/update-e2e-rotation.sh run <dir>      the scenarios. Refuses unless this
#                                             is a GitHub-hosted runner (or
#                                             PACER_UPDATE_E2E_DISPOSABLE_MAC=yes
#                                             on a VM), as bin/update-e2e.sh does
#
# The client is bin/update-e2e.sh's test app (UpdateE2E/): Pacer's own update
# code against the Sparkle Pacer ships. Three keys are made in <dir> by
# bin/sparkle-eddsa.swift keygen: a (the old key), b (the new one), c (a
# stranger's). Never the release key, which nothing here reads.
#
# A variant is <signing>-<build><key>: build 1 is the release every Mac has,
# 2 the rotation release, 3 the one after it, and the letter is the public key
# the app embeds (SUPublicEDKey). Variants differ only in Info.plist, which is
# all a release's version and key are. With PACER_UPDATE_E2E_CLIENT_SPARKLE set
# (bin/update-e2e.sh), build 1 also has that Sparkle and every later build the
# pinned one, so the same scenarios show the old client installing the release
# that bumps it, in full and by delta, and the new client the release after it.
#
# Two ways of signing the apps, because what Sparkle allows depends on it
# (SUUpdateValidator.m -validateUpdateForHost:…, "Either DSA must be valid, or
# Apple Code Signing must be valid"):
#   adhoc    as bin/update-e2e.sh signs: an ad hoc signature, whose designated
#            requirement is its own cdhash, so no build satisfies another's.
#            Sparkle's code-signing check never passes: EdDSA alone decides.
#   matched  ad hoc with an explicit designated requirement (the bundle
#            identifier), so every build satisfies every other's. It stands in
#            for one Developer ID team across releases, which is what Pacer's
#            releases have: Sparkle's code-signing check passes. It proves
#            Sparkle's branch, not the team's certificate.
#
# Scenarios (`run`), each from a clean install of its starting build:
#   adhoc
#     rotate-then-next       1a is offered 2b signed with a: installs, and
#                            trusts b. Then 3b signed with b: installs.
#     skipped-rotation       1a is offered 3b signed with b (2b is in the feed
#                            too): refused, and it never falls back to 2b.
#     stepping-stone         the same feed, but 3b carries
#                            sparkle:minimumUpdateVersion 2: 1a installs 2b,
#                            then 3b, nobody clicking.
#     deltas-rotate          rotate-then-next with a delta for each step.
#     deltas-skipped         skipped-rotation with a delta 1 -> 3 signed with b.
#     foreign-key            1a is offered 3c signed with c: refused.
#     two-enclosures-a-first 2b is offered 3b with two <enclosure>s, signed a
#     two-enclosures-b-first then b, and the other way round: only the first
#                            one counts.
#   matched
#     skipped-rotation       1a is offered 3b signed with b: installs (the
#                            code-signing fallback), and trusts b.
#     deltas-skipped         the same with a delta signed with b: the delta is
#                            refused, the full archive installs.
#     foreign-signature      1a is offered 3b signed with c: refused, matching
#                            code signature or not.
#     old-key-after-rotation 2b is offered 3b signed with a: refused.
#
# Every scenario prints what the client did (its own log, Sparkle's lines, the
# installer's lines from the unified log, the requests the server answered)
# whether it passed or not, and a table of all of them at the end. Exit 0 only
# if every check holds.
set -euo pipefail

# shellcheck source=bin/update-e2e.sh
source "$(cd "$(dirname "$0")" && pwd)/update-e2e.sh"

plan() {
    sed -n '2,66p' "$0" | sed 's/^# \{0,1\}//'
}

KEYS="a b c"
# Sparkle's log subsystem (SULog.m: os_log_create(SPARKLE_BUNDLE_IDENTIFIER, …)).
SPARKLE_SUBSYSTEM=org.sparkle-project.Sparkle

rot_app() { echo "$1/rot/apps/$2/${APP_NAME}.app"; }   # rot_app <out> <variant>
rot_pub() { cat "$1/rot/keys/$2.pub"; }                # rot_pub <out> <key>

# ---- build -----------------------------------------------------------------

find_binary_delta() {
    # Sparkle's prebuilt tools are in its SPM artifact bundle, next to the
    # checkout the test app was just built from.
    local out="$1" dir found
    if [ -n "${SPARKLE_BIN:-}" ]; then
        [ -x "${SPARKLE_BIN}/BinaryDelta" ] && { echo "${SPARKLE_BIN}/BinaryDelta"; return; }
        die "no BinaryDelta in SPARKLE_BIN=${SPARKLE_BIN}"
    fi
    for dir in "${out}/dd" "${REPO_ROOT}/UpdateE2E/Build" "${REPO_ROOT}/Build" "${REPO_ROOT}/build"; do
        [ -d "${dir}" ] || continue
        found="$(find "${dir}" -path '*/Sparkle/bin/BinaryDelta' -type f -perm -u+x 2>/dev/null | head -1 || true)"
        [ -n "${found}" ] && { echo "${found}"; return; }
    done
    die "BinaryDelta not found (set SPARKLE_BIN to the folder that holds it)"
}

make_variant() {
    # make_variant <out> <signing> <build> <key>
    local out="$1" signing="$2" n="$3" key="$4"
    local app; app="$(rot_app "${out}" "${signing}-${n}${key}")"
    mkdir -p "$(dirname "${app}")"
    local base="${out}/rot/base"
    # The Mac that has not updated yet, on its own Sparkle if one was asked for.
    if [ "${n}" = 1 ] && [ -d "${out}/rot/base-client" ]; then base="${out}/rot/base-client"; fi
    ditto "${base}/${APP_NAME}.app" "${app}"
    /usr/libexec/PlistBuddy \
        -c "Set :CFBundleVersion ${n}" \
        -c "Set :CFBundleShortVersionString 0.0.${n}" \
        -c "Set :SUPublicEDKey $(rot_pub "${out}" "${key}")" \
        "${app}/Contents/Info.plist"
    case "${signing}" in
        adhoc) sign_app "${app}" ;;
        matched) sign_app "${app}" "identifier \"${BUNDLE_ID}\"" ;;
        *) die "unknown signing '${signing}'" ;;
    esac
}

sign_with_every_key() {
    # A signature is detached (it lives in the appcast), so one file can be
    # offered under any key: <file>.sig.<key> for each of them.
    local out="$1" file="$2" key sig
    for key in ${KEYS}; do
        sig="$("${out}/rot/eddsa" sign "${out}/rot/keys/${key}.key" "${file}")"
        [ "$("${out}/rot/eddsa" verify "$(rot_pub "${out}" "${key}")" "${sig}" "${file}")" = OK ] \
            || die "signature of ${file} with key ${key} does not verify"
        printf '%s\n' "${sig}" > "${file}.sig.${key}"
    done
}

make_archive() {
    # make_archive <out> <variant>: rot/archives/<variant>.zip
    local out="$1" variant="$2"
    local zip="${out}/rot/archives/${variant}.zip"
    ditto -c -k --sequesterRsrc --keepParent "$(rot_app "${out}" "${variant}")" "${zip}"
    sign_with_every_key "${out}" "${zip}"
}

make_delta() {
    # make_delta <out> <signing> <from> <to>: rot/archives/<signing>-<from>-<to>.delta,
    # applied to a copy of <from> and compared with <to> before it is signed,
    # as bin/sparkle-deltas.sh proves a release's.
    local out="$1" signing="$2" from="$3" to="$4"
    local old new delta work
    old="$(rot_app "${out}" "${signing}-${from}")"
    new="$(rot_app "${out}" "${signing}-${to}")"
    delta="${out}/rot/archives/${signing}-${from}-${to}.delta"
    work="${out}/rot/work/${signing}-${from}-${to}"
    rm -rf "${work}"; mkdir -p "${work}/old" "${work}/patched"
    "${BINARY_DELTA}" create "${old}" "${new}" "${delta}" > "${work}/create.log" 2>&1 \
        || { cat "${work}/create.log"; die "BinaryDelta create failed for ${delta}"; }
    ditto "${old}" "${work}/old/${APP_NAME}.app"
    "${BINARY_DELTA}" apply "${work}/old/${APP_NAME}.app" "${work}/patched/${APP_NAME}.app" "${delta}" > "${work}/apply.log" 2>&1 \
        || { cat "${work}/apply.log"; die "BinaryDelta apply failed for ${delta}"; }
    diff -r "${new}" "${work}/patched/${APP_NAME}.app" > "${work}/diff.log" 2>&1 \
        || { head -20 "${work}/diff.log"; die "${delta} does not reproduce ${signing}-${to}"; }
    codesign --verify --deep --strict "${work}/patched/${APP_NAME}.app"
    rm -rf "${work}"
    sign_with_every_key "${out}" "${delta}"
}

build_rotation() {
    local out; out="$(abs "$1")"
    local rot="${out}/rot"
    command -v xcodegen >/dev/null || die "xcodegen is needed (brew install xcodegen)"
    rm -rf "${rot}"
    mkdir -p "${rot}/keys" "${rot}/archives" "${rot}/base"
    if [ -n "${CLIENT_SPARKLE}" ]; then mkdir -p "${rot}/base-client"; fi

    # The signer, compiled once: every archive and delta is signed three times.
    swiftc -O -o "${rot}/eddsa" "${REPO_ROOT}/bin/sparkle-eddsa.swift"
    local key
    for key in ${KEYS}; do
        "${rot}/eddsa" keygen "${rot}/keys/${key}.key" > "${rot}/keys/${key}.pub"
        say "throwaway EdDSA key ${key}: public $(rot_pub "${out}" "${key}") (generated here; not the release key)"
    done

    # One build of the test app, and another with the client's Sparkle if one
    # was asked for. bin/update-e2e.sh's `build` may have left them in <dir>.
    if [ -d "${out}/v1/${APP_NAME}.app" ] && [ -d "${out}/v2/${APP_NAME}.app" ]; then
        say "reusing the builds in ${out}"
        if [ -n "${CLIENT_SPARKLE}" ]; then ditto "${out}/v1/${APP_NAME}.app" "${rot}/base-client/${APP_NAME}.app"; fi
        ditto "${out}/v2/${APP_NAME}.app" "${rot}/base/${APP_NAME}.app"
    else
        if [ -n "${CLIENT_SPARKLE}" ]; then
            say "building the test app with Sparkle ${CLIENT_SPARKLE}, for build 1"
            generate_project "${CLIENT_SPARKLE}"
            xcode_build "${out}" 1 "$(rot_pub "${out}" a)"
            ditto "${built_product}" "${rot}/base-client/${APP_NAME}.app"
        fi
        # Last, so the BinaryDelta found below is the pinned Sparkle's, as a
        # release's is.
        generate_project
        say "building the test app once"
        xcode_build "${out}" 1 "$(rot_pub "${out}" a)"
        ditto "${built_product}" "${rot}/base/${APP_NAME}.app"
    fi
    has_sparkle "${rot}/base/${APP_NAME}.app" "$(pinned_sparkle)"
    if [ -n "${CLIENT_SPARKLE}" ]; then has_sparkle "${rot}/base-client/${APP_NAME}.app" "${CLIENT_SPARKLE}"; fi
    BINARY_DELTA="$(find_binary_delta "${out}")"
    say "BinaryDelta: ${BINARY_DELTA}"

    local variant
    for variant in "adhoc 1 a" "adhoc 2 b" "adhoc 3 b" "adhoc 3 c" "matched 1 a" "matched 2 b" "matched 3 b"; do
        # shellcheck disable=SC2086
        make_variant "${out}" ${variant}
    done
    say "designated requirements: adhoc $(codesign -d -r- "$(rot_app "${out}" adhoc-1a)" 2>&1 | sed -n 's/^.*designated => //p'); matched $(codesign -d -r- "$(rot_app "${out}" matched-1a)" 2>&1 | sed -n 's/^.*designated => //p')"
    # What Sparkle's code-signing check asks, here with codesign: does a later
    # build satisfy the installed build's designated requirement?
    if codesign --verify -R="$(codesign -d -r- "$(rot_app "${out}" adhoc-1a)" 2>&1 | sed -n 's/^.*designated => //p')" \
            "$(rot_app "${out}" adhoc-3b)" 2>/dev/null; then
        die "adhoc: build 3 satisfies build 1's designated requirement; it must not"
    fi
    codesign --verify -R="$(codesign -d -r- "$(rot_app "${out}" matched-1a)" 2>&1 | sed -n 's/^.*designated => //p')" \
        "$(rot_app "${out}" matched-3b)" \
        || die "matched: build 3 does not satisfy build 1's designated requirement"

    for variant in adhoc-2b adhoc-3b adhoc-3c matched-3b; do make_archive "${out}" "${variant}"; done
    make_delta "${out}" adhoc 1a 2b
    make_delta "${out}" adhoc 2b 3b
    make_delta "${out}" adhoc 1a 3b
    make_delta "${out}" matched 1a 3b
    (cd "${rot}/archives" && ls -l ./*.zip ./*.delta | awk '{ print "  " $5 " B  " $9 }')
    say "built the rotation variants in ${rot}"
}

# ---- run -------------------------------------------------------------------

rot_feed() {
    # rot_feed <out> <item>...: an appcast offering those items, in that order.
    # An item is ;-separated fields:
    #   v=<build>
    #   full=<file>@<key>[,<file>@<key>]   one <enclosure> each, in that order
    #   deltas=<from build>:<file>@<key>[,…]
    #   min=<build>                        sparkle:minimumUpdateVersion
    local out="$1"; shift
    python3 -I - "${out}" "${FEED_URL}" "${APP_NAME}" "$@" <<'PY'
import os, sys
from email.utils import formatdate
out, base, name, *specs = sys.argv[1:]
archives = os.path.join(out, "rot", "archives")

def enclosure(ref, extra=""):
    file, key = ref.split("@")
    sig = open(os.path.join(archives, f"{file}.sig.{key}")).read().strip()
    length = os.path.getsize(os.path.join(archives, file))
    return (f'<enclosure url="{base}/{file}" length="{length}" type="application/octet-stream"'
            f'{extra} sparkle:edSignature="{sig}"/>')

items = []
for spec in specs:
    f = dict(part.split("=", 1) for part in spec.split(";"))
    n = f["v"]
    lines = [
        f"<title>{name} 0.0.{n}</title>",
        f"<pubDate>{formatdate(usegmt=True)}</pubDate>",
        f"<sparkle:version>{n}</sparkle:version>",
        f"<sparkle:shortVersionString>0.0.{n}</sparkle:shortVersionString>",
        "<sparkle:minimumSystemVersion>15.0</sparkle:minimumSystemVersion>",
    ]
    if "min" in f:
        lines.append(f"<sparkle:minimumUpdateVersion>{f['min']}</sparkle:minimumUpdateVersion>")
    lines += [enclosure(ref) for ref in f["full"].split(",")]
    if "deltas" in f:
        lines.append("<sparkle:deltas>")
        for delta in f["deltas"].split(","):
            source, ref = delta.split(":", 1)
            lines.append("  " + enclosure(ref, f' sparkle:deltaFrom="{source}"'))
        lines.append("</sparkle:deltas>")
    items.append("    <item>\n" + "\n".join("      " + line for line in lines) + "\n    </item>")
feed = f"""<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>{name}</title>
{chr(10).join(items)}
  </channel>
</rss>
"""
path = os.path.join(out, "feed", "appcast.xml")
tmp = path + ".tmp"
open(tmp, "w").write(feed)
os.replace(tmp, path)
PY
}

scenario=""        # <signing>/<name>, for the table
scenario_since=""  # local time the scenario began, for `log show --start`
leg_mark=0         # app.log lines before the current leg
verdict=""
results=()

rot_begin() {
    # rot_begin <out> <signing> <name> <starting variant> <title>
    local out="$1"
    scenario="$2/$3"
    say "rotation ${scenario}: $5"
    reset "${out}" "$(rot_app "${out}" "$2-$4")"
    touch "${HANDLES}/mirror-sparkle-log"
    local file
    for file in "${out}/rot/archives/"*.zip "${out}/rot/archives/"*.delta; do
        ln -s "${file}" "${out}/feed/$(basename "${file}")"
    done
    scenario_since="$(date '+%Y-%m-%d %H:%M:%S')"
    leg_mark=0
    verdict=""
}

leg() { leg_mark="$(wc -l < "${LOG}" | tr -d ' ')"; }

since_leg() { tail -n "+$((leg_mark + 1))" "${LOG}" 2>/dev/null || true; }

await() {
    # await <build> [seconds]: what the client did with the offer, from its log
    # since the leg began. installed: it relaunched as <build>. refused: two
    # armed attempts in a row got past the feed and failed (bin/update-e2e.sh
    # scenario 2 reads a missing archive the same way; the requests tell the
    # two apart).
    local target="$1" seconds="${2:-180}" _ lines
    verdict="timeout"
    for _ in $(seq 1 $((seconds * 2))); do
        lines="$(since_leg)"
        if grep -Eq "launched build=${target} " <<<"${lines}"; then verdict="installed"; break; fi
        if grep -Eq 'STATUS .*update\.arm\.download_failed=2' <<<"${lines}"; then verdict="refused"; break; fi
        sleep 0.5
    done
    echo "  ..    offered build ${target}: ${verdict}"
}

record() {
    # record <expected> <what the row says>: one line of the table, and the
    # check that the client did what Sparkle's source says it does.
    local expected="$1" what="$2"
    check "${scenario}: ${what}: ${expected}" eq "${verdict}" "${expected}"
    results+=("${scenario}|${what}|${expected}|${verdict}")
}

installed_key() {
    /usr/libexec/PlistBuddy -c 'Print :SUPublicEDKey' "${APP}/Contents/Info.plist" 2>/dev/null || echo none
}
trusts() { [ "$(installed_key)" = "$(rot_pub "$1" "$2")" ]; }   # trusts <out> <key>

installer_log=""
read_installer_log() {
    # The installer (Autoupdate) is another process: its lines are only in the
    # unified log. The updater's own are in app.log too ([Sparkle]).
    local out="$1"
    mkdir -p "${out}/rot/logs"
    installer_log="${out}/rot/logs/$(tr / - <<<"${scenario}").log"
    log show --start "${scenario_since}" --style compact --info \
        --predicate "subsystem == \"${SPARKLE_SUBSYSTEM}\"" > "${installer_log}" 2>/dev/null || true
}

said() {
    # said <extended regex>: Sparkle wrote that, in the updater or the installer.
    grep -Eq -- "$1" "${LOG}" "${installer_log}" 2>/dev/null
}

rot_evidence() {
    local out="$1"
    echo "  -- app log (launches, STATUS, [Update], and Sparkle's own lines)"
    grep -E '\[(Update|E2E|Sparkle)\]' "${LOG}" 2>/dev/null | sed 's/^/     /' || true
    echo "  -- the installer and updater in the unified log (errors and signature lines)"
    grep -E 'Error|EdDSA|DSA|Code Sign|code sign|signature|delta|Falling back|fallback' "${installer_log}" 2>/dev/null \
        | grep -v 'downloads when Pacer can install it' | tail -40 | sed 's/^/     /' || true
    echo "  -- archive and delta requests"
    grep -E 'GET /[^ ]+\.(zip|delta)' "${out}/server.log" 2>/dev/null | sed 's/^/     /' || true
}

rot_end() {
    local out="$1"
    rm -f "${HANDLES}/install-now"
    read_installer_log "${out}"
}

rot_close() {
    rot_evidence "$1"
    stop_app
    stop_server
}

offer() {
    # offer <out> <version>: launch with the feed as it stands, wait for the
    # client to find <version> and defer it, then make it the install moment.
    local out="$1" version="$2"
    start_server "${out}"
    launch
    wait_for 60 "build $(installed_build) launched" "launched build=$(installed_build) " || return 1
    wait_for 120 "it found ${version} and deferred it" "STATUS phase=available offered=${version//./\\.} " || return 1
    check "nothing downloaded before the install moment" eq "$(grep -Ec '\.(zip|delta)' "${out}/server.log" || true)" 0
    touch "${HANDLES}/install-now"
}

stays_on() {
    # The checks every refusal shares.
    local out="$1" build="$2" key="$3"
    check "still build ${build}" eq "$(installed_build)" "${build}"
    check "still trusts key ${key}" trusts "${out}" "${key}"
    check "never relaunched" eq "$(log_count 'launched build=')" 1
    check "still running" eq "$(app_pids | wc -l | tr -d ' ')" 1
}

NEW_KEY_NO_CODE_SIGNING="has a new \(Ed\)DSA key that doesn't match the previous one, and the app is signed with a new Code Signing identity that doesn't match"
KEY_IN_UPDATE_MISMATCH="public key shipped with the update doesn't match the signature"
DELTA_PREVALIDATION="\(Ed\)DSA signature validation before unarchiving failed"
EDDSA_MISMATCH="EdDSA signature does not match"

# -- adhoc --------------------------------------------------------------------

s_rotate_then_next() {
    # s_rotate_then_next <out> <name> <with deltas: yes|no>
    local out="$1" name="$2" deltas="$3"
    local rotation="v=2;full=adhoc-2b.zip@a" next="v=3;full=adhoc-3b.zip@b"
    if [ "${deltas}" = yes ]; then
        rotation="${rotation};deltas=1:adhoc-1a-2b.delta@a"
        next="${next};deltas=2:adhoc-2b-3b.delta@b,1:adhoc-1a-3b.delta@b"
    fi
    rot_begin "${out}" adhoc "${name}" 1a "key a client; the rotation release (embeds b, signed with a), then the next (signed with b)"
    rot_feed "${out}" "${rotation}"
    offer "${out}" 0.0.2 || return
    await 2
    record installed "client on a, offered the rotation release (embeds b) signed with a"
    check "the installed bundle is build 2" eq "$(installed_build)" 2
    check "it now trusts key b" trusts "${out}" b
    if [ "${deltas}" = yes ]; then
        check "it took the delta" eq "$(requests "${out}" adhoc-1a-2b.delta 200)" 1
        check "and never the full archive" eq "$(grep -c 'GET /adhoc-2b.zip' "${out}/server.log" || true)" 0
    else
        check "the archive downloaded once" eq "$(requests "${out}" adhoc-2b.zip 200)" 1
    fi

    leg
    rot_feed "${out}" "${next}" "${rotation}"
    touch "${HANDLES}/check-now"
    await 3
    record installed "rotated client (now b), offered the next release signed with b"
    sleep 10
    check "the installed bundle is build 3" eq "$(installed_build)" 3
    check "it trusts key b" trusts "${out}" b
    check "three launches: 1, 2, 3" eq "$(log_count 'launched build=')" 3
    if [ "${deltas}" = yes ]; then
        check "it took the delta from 2" eq "$(requests "${out}" adhoc-2b-3b.delta 200)" 1
        check "and never the full archive" eq "$(grep -c 'GET /adhoc-3b.zip' "${out}/server.log" || true)" 0
    else
        check "the archive downloaded once" eq "$(requests "${out}" adhoc-3b.zip 200)" 1
    fi
    rot_end "${out}"
}

s_skipped_rotation_adhoc() {
    local out="$1" name="$2" deltas="$3"
    local next="v=3;full=adhoc-3b.zip@b"
    [ "${deltas}" = yes ] && next="${next};deltas=2:adhoc-2b-3b.delta@b,1:adhoc-1a-3b.delta@b"
    rot_begin "${out}" adhoc "${name}" 1a "key a client that skipped the rotation release; the newest is signed with b only"
    rot_feed "${out}" "${next}" "v=2;full=adhoc-2b.zip@a"
    offer "${out}" 0.0.3 || return
    await 3
    record refused "client on a that skipped the rotation release, offered a release signed with b; no matching code signature$([ "${deltas}" = yes ] && echo '; delta present')"
    stays_on "${out}" 1 a
    rot_end "${out}"
    check "the archive was downloaded each time, so this is no missing file" ge "$(requests "${out}" adhoc-3b.zip 200)" 2
    check "it never fell back to the rotation release" eq "$(grep -c 'GET /adhoc-2b' "${out}/server.log" || true)" 0
    check "Sparkle: new key, and no code signing match" said "${NEW_KEY_NO_CODE_SIGNING}"
    if [ "${deltas}" = yes ]; then
        check "the delta was tried first" ge "$(requests "${out}" adhoc-1a-3b.delta 200)" 1
        check "Sparkle refused the delta before unarchiving it" said "${DELTA_PREVALIDATION}"
    fi
}

s_stepping_stone() {
    local out="$1"
    rot_begin "${out}" adhoc stepping-stone 1a "the same feed, but the release signed with b carries sparkle:minimumUpdateVersion 2"
    rot_feed "${out}" "v=3;full=adhoc-3b.zip@b;min=2" "v=2;full=adhoc-2b.zip@a"
    offer "${out}" 0.0.2 || return
    check "build 1 was never offered 0.0.3" eq "$(log_count 'offered=0\.0\.3 ')" 0
    await 2
    record installed "client on a, offered [3 signed with b, minimumUpdateVersion 2] and [2 signed with a]: takes 2"
    check "the installed bundle is build 2" eq "$(installed_build)" 2
    check "3's archive was not requested from build 1" eq "$(grep -c 'GET /adhoc-3b.zip' "${out}/server.log" || true)" 0

    # No check is asked for: Pacer's own catch-up check, two minutes after a
    # launch on a new build (UpdateRetryPolicy.catchUpDelay), finds 3.
    leg
    await 3 240
    record installed "the same client, now on 2 (key b), nobody clicking: takes 3"
    sleep 10
    check "the installed bundle is build 3" eq "$(installed_build)" 3
    check "it trusts key b" trusts "${out}" b
    check "three launches: 1, 2, 3" eq "$(log_count 'launched build=')" 3
    check "each archive downloaded once" eq "$(requests "${out}" adhoc-2b.zip 200)/$(requests "${out}" adhoc-3b.zip 200)" 1/1
    rot_end "${out}"
}

s_foreign_key() {
    local out="$1"
    rot_begin "${out}" adhoc foreign-key 1a "key a client; a release that embeds a stranger's key c and is signed with it"
    rot_feed "${out}" "v=3;full=adhoc-3c.zip@c"
    offer "${out}" 0.0.3 || return
    await 3
    record refused "client on a, offered a release that embeds key c and is signed with c; no matching code signature"
    stays_on "${out}" 1 a
    rot_end "${out}"
    check "the archive was downloaded each time" ge "$(requests "${out}" adhoc-3c.zip 200)" 2
    check "Sparkle: new key, and no code signing match" said "${NEW_KEY_NO_CODE_SIGNING}"
}

s_two_enclosures() {
    # s_two_enclosures <out> <first key> <second key> <expected>
    local out="$1" first="$2" second="$3" expected="$4"
    rot_begin "${out}" adhoc "two-enclosures-${first}-first" 2b "key b client; one item with two <enclosure>s for the same archive, signed ${first} then ${second}"
    rot_feed "${out}" "v=3;full=adhoc-3b.zip@${first},adhoc-3b.zip@${second}"
    offer "${out}" 0.0.3 || return
    await 3
    record "${expected}" "client on b, offered one item with two enclosures signed ${first} then ${second}"
    if [ "${expected}" = installed ]; then
        sleep 10
        check "the installed bundle is build 3" eq "$(installed_build)" 3
        rot_end "${out}"
    else
        stays_on "${out}" 2 b
        rot_end "${out}"
        check "Sparkle: the key in the update does not match the signature" said "${KEY_IN_UPDATE_MISMATCH}"
    fi
}

# -- matched ------------------------------------------------------------------

s_skipped_rotation_matched() {
    local out="$1" name="$2" deltas="$3"
    local next="v=3;full=matched-3b.zip@b"
    [ "${deltas}" = yes ] && next="${next};deltas=1:matched-1a-3b.delta@b"
    rot_begin "${out}" matched "${name}" 1a "key a client that skipped the rotation release; signed with b only, and the code signature matches"
    rot_feed "${out}" "${next}"
    offer "${out}" 0.0.3 || return
    await 3
    record installed "client on a that skipped the rotation release, offered a release signed with b; code signature matches$([ "${deltas}" = yes ] && echo '; delta present')"
    sleep 10
    check "the installed bundle is build 3" eq "$(installed_build)" 3
    check "it now trusts key b" trusts "${out}" b
    check "two launches: 1, 3" eq "$(log_count 'launched build=')" 2
    check "the archive downloaded once" eq "$(requests "${out}" matched-3b.zip 200)" 1
    rot_end "${out}"
    check "Sparkle: the EdDSA check against key a failed, and it installed anyway" said "${EDDSA_MISMATCH}"
    if [ "${deltas}" = yes ]; then
        check "the delta was tried first" eq "$(requests "${out}" matched-1a-3b.delta 200)" 1
        check "Sparkle refused the delta before unarchiving it" said "${DELTA_PREVALIDATION}"
    fi
}

s_bad_signature_matched() {
    # s_bad_signature_matched <out> <name> <starting variant> <its key> <signed with> <title>
    local out="$1" name="$2" start="$3" holds="$4" signer="$5" title="$6"
    rot_begin "${out}" matched "${name}" "${start}" "${title}"
    rot_feed "${out}" "v=3;full=matched-3b.zip@${signer}"
    offer "${out}" 0.0.3 || return
    await 3
    record refused "client on ${holds}, offered a release that embeds b but is signed with ${signer}; code signature matches"
    stays_on "${out}" "${start%?}" "${holds}"
    rot_end "${out}"
    check "the archive was downloaded each time" ge "$(requests "${out}" matched-3b.zip 200)" 2
    check "Sparkle: the key in the update does not match the signature" said "${KEY_IN_UPDATE_MISMATCH}"
}

summary() {
    local row
    {
        echo "### Key-rotation rehearsal (throwaway keys, Sparkle $(pinned_sparkle)${CLIENT_SPARKLE:+; build 1 on ${CLIENT_SPARKLE}})"
        echo
        echo "| Signing/scenario | Offer | Expected | Client did |"
        echo "| --- | --- | --- | --- |"
        for row in ${results[@]+"${results[@]}"}; do
            IFS='|' read -r s what expected observed <<<"${row}"
            echo "| ${s} | ${what} | ${expected} | **${observed}** |"
        done
        echo
        echo "adhoc: no build satisfies another's designated requirement (EdDSA alone decides). matched: every build does (stands in for one Developer ID team)."
    } | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
}

run_one() {
    # run_one <out> <scenario function> [args…]: a scenario, its evidence
    # whatever happened, and the full dump if a check failed.
    local out="$1"; shift
    local before="${failures}"
    "$@" || true
    [ -n "${installer_log}" ] || read_installer_log "${out}"
    rot_close "${out}"
    [ "${failures}" -eq "${before}" ] || dump "${out}"
    installer_log=""
}

run_rotation() {
    require_disposable
    local out; out="$(abs "$1")"
    [ -d "$(rot_app "${out}" adhoc-1a)" ] && [ -f "${out}/rot/archives/matched-1a-3b.delta" ] \
        || die "nothing built in ${out}: run 'bin/update-e2e-rotation.sh build ${out}' first"
    trap 'stop_app; stop_server' EXIT
    sw_vers | sed 's/^/  /'
    say "Sparkle: build 1 $(sparkle_of "$(rot_app "${out}" adhoc-1a)"), builds 2 and 3 $(sparkle_of "$(rot_app "${out}" adhoc-2b)")"
    run_one "${out}" s_rotate_then_next "${out}" rotate-then-next no
    run_one "${out}" s_skipped_rotation_adhoc "${out}" skipped-rotation no
    run_one "${out}" s_stepping_stone "${out}"
    run_one "${out}" s_rotate_then_next "${out}" deltas-rotate yes
    run_one "${out}" s_skipped_rotation_adhoc "${out}" deltas-skipped yes
    run_one "${out}" s_foreign_key "${out}"
    run_one "${out}" s_two_enclosures "${out}" a b refused
    run_one "${out}" s_two_enclosures "${out}" b a installed
    run_one "${out}" s_skipped_rotation_matched "${out}" skipped-rotation no
    run_one "${out}" s_skipped_rotation_matched "${out}" deltas-skipped yes
    run_one "${out}" s_bad_signature_matched "${out}" foreign-signature 1a a c \
        "key a client; a release that embeds b but is signed with a stranger's key c"
    run_one "${out}" s_bad_signature_matched "${out}" old-key-after-rotation 2b b a \
        "key b client; a release signed with the old key a"
    summary
    if [ "${failures}" -eq 0 ]; then
        say "key-rotation rehearsal: every check held"
    else
        die "key-rotation rehearsal: ${failures} check(s) failed"
    fi
}

case "${1:-}" in
    build) [ $# -eq 2 ] || die "usage: bin/update-e2e-rotation.sh build <dir>"; build_rotation "$2" ;;
    run) [ $# -eq 2 ] || die "usage: bin/update-e2e-rotation.sh run <dir>"; run_rotation "$2" ;;
    "") plan ;;
    *) die "unknown command '$1' (build, run, or nothing for the plan)" ;;
esac
