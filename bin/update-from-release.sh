#!/usr/bin/env bash
# update-from-release.sh — the published Pacer updates itself to the build a release run just made, with
# everything it knew intact. Only at the end of release.yml's manual run, on its runner.
#
#   bin/update-from-release.sh                                   says what it does
#   bin/update-from-release.sh DMG VERSION BUILD SIGNATURE LENGTH [FROM_VERSION]
#                                                                does it, in about 20 minutes
#
# DMG is the signed and notarized one of the run, VERSION and BUILD are its CFBundleShortVersionString and
# CFBundleVersion, SIGNATURE is what "Sign Sparkle update" made of it (the base64 text, or the whole
# sparkle:edSignature="…" attribute), LENGTH its size in bytes. FROM_VERSION is the release to start from
# (1.2.3, no v); without one, the newest on GitHub. It is downloaded from the public release: no token.
#
# It installs into /Applications, trusts a certificate for this runner, edits /etc/hosts and starts the
# program that was published, which nobody's own Mac may suffer: it refuses unless CI and GITHUB_ACTIONS
# are set. It needs no secret and refuses to run where one of the release's is in reach.
#
# What it does, in this order:
#   1. A home with an invented history (bin/dev-invented.py --into-home): 45 days, two kinds of model,
#      several projects. And what a person has set: an alert for a day's cost, and the dashboard closed.
#   2. The published release from its DMG, in /Applications. Then /etc/hosts sends pacer.andrechek.com,
#      raw.githubusercontent.com and the hosts of Sentry and PostHog to 127.0.0.1 and telemetry is off, so
#      that no request of this is counted as a person's Mac.
#   3. An appcast with the new DMG at https://localhost:PORT/, under a certificate made here and trusted on
#      this runner only (0.9 has no exception for http). `defaults write SUFeedURL` points the app at it.
#   4. The old app starts and counts the history. Its totals by day and model are written down: from its
#      own store (0.9 has no command for them), and from `pacer usage` where it has one.
#   5. Nobody clicks. With no window open the app installs by itself ten minutes after its start
#      (UpdateInstallPolicy.noWindow). Should that not have happened by minute 13 and the update be
#      downloaded, it is quit with the quit Apple event, which Sparkle installs at. The line says which.
#   6. Checks, one line each, exit 1 on any FAIL: the bundle is the new version, signed and notarized; the
#      app runs; the engine answers; it counts the old history to the same totals by day and model; from 0.9
#      the old store is where it was, and `pacer import mac-store` takes it in with what the person set;
#      no crash report; no [Hang] in the log since the update; no key of the release in reach.
#   7. Everything it made is taken away, also when it fails, which also prints the end of both logs.
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PORT=8472
APP=/Applications/Pacer.app
BUNDLE_ID=com.ericandrechek.pacer
GROUP_ID=YZXWMJ5VBY.com.ericandrechek.pacer
ENGINE_LABEL=com.ericandrechek.pacer.engine
SOCKET="${HOME}/Library/Application Support/pacer-core/pacer.sock"
GROUP_DIR="${HOME}/Library/Group Containers/${GROUP_ID}"
STORE="${GROUP_DIR}/pacer.sqlite"
APP_LOG="${HOME}/Library/Logs/Pacer/Pacer.err.log"
# What a person had set, as 0.9 keeps it (core/crates/import-mac/src/preferences.rs).
DAY_COST_USD=7.5
# The update by itself: 10 quiet minutes, one for the timer, the download and the install.
IDLE_WAIT=$((13 * 60))
QUIT_WAIT=$((3 * 60))
# Blocked in /etc/hosts. Those of the engine's own come from the run's variables, which are no secrets.
BLOCKED_HOSTS="pacer.andrechek.com raw.githubusercontent.com ericandrechek.github.io us.i.posthog.com o4506596663427072.ingest.us.sentry.io"

plan() { sed -n '2,/^set /p' "$0" | sed '$d; s/^# \{0,1\}//'; }
say() { echo "==> $*"; }
die() { echo "update-from-release: $*" >&2; exit 2; }

if [ $# -eq 0 ]; then plan; exit 0; fi
[ $# -ge 5 ] && [ $# -le 6 ] || die "usage: bin/update-from-release.sh DMG VERSION BUILD SIGNATURE LENGTH [FROM_VERSION]"
if [ -z "${CI:-}" ] || [ -z "${GITHUB_ACTIONS:-}" ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]; then
    die "this installs into /Applications, trusts a certificate and edits /etc/hosts: only on a runner that GitHub hosts (CI, GITHUB_ACTIONS and RUNNER_ENVIRONMENT=github-hosted are set there)"
fi

NEW_DMG="$1" NEW_VERSION="$2" NEW_BUILD="$3" LENGTH="$5" FROM="${6:-}"
SIGNATURE="$(printf '%s' "$4" | sed -E 's/^sparkle:edSignature=//; s/^"//; s/"$//')"
[ -f "${NEW_DMG}" ] || die "no such DMG: ${NEW_DMG}"
case "${NEW_BUILD}" in ''|*[!0-9]*) die "BUILD is a number, not '${NEW_BUILD}'" ;; esac
case "${LENGTH}" in ''|*[!0-9]*) die "LENGTH is a number of bytes, not '${LENGTH}'" ;; esac
[ "$(stat -f %z "${NEW_DMG}")" = "${LENGTH}" ] || die "${NEW_DMG} is not ${LENGTH} bytes"
[ -n "${SIGNATURE}" ] || die "SIGNATURE is empty"

# ---- no key of the release in reach (before anything is installed)

secrets_in_reach() {
    local found=0 name
    for name in SPARKLE_ED_PRIVATE_KEY MACOS_CERTIFICATE MACOS_CERTIFICATE_PASSWORD KEYCHAIN_PASSWORD \
                NOTARY_KEY_P8 NOTARY_KEY_ID NOTARY_ISSUER_ID SENTRY_AUTH_TOKEN GH_TOKEN GITHUB_TOKEN; do
        if [ -n "${!name:-}" ]; then echo "  in the environment: ${name}"; found=1; fi
    done
    local file
    for file in "${RUNNER_TEMP:-/nonexistent}/sparkle.key" "${RUNNER_TEMP:-/nonexistent}/cert.p12" \
                "${RUNNER_TEMP:-/nonexistent}/notary-key.p8" "${RUNNER_TEMP:-/nonexistent}/build.keychain-db"; do
        if [ -e "${file}" ]; then echo "  a file: ${file}"; found=1; fi
    done
    local identities
    identities="$(security find-identity -v -p codesigning 2>/dev/null | grep -c 'Developer ID' || true)"
    if [ "${identities}" != 0 ]; then echo "  ${identities} Developer ID identities in a keychain"; found=1; fi
    return "${found}"
}

# ---- what is made, and its removal

WORK="$(mktemp -d "${RUNNER_TEMP:-/tmp}/update-from-release.XXXXXX")"
server_pid=""
hosts_saved=""
cert_trusted=""
failures=0
how="not yet"

limited() {
    # limited <seconds> <command...>: ends the command, and says so, after that long. There is no
    # `timeout` here. The command's own status otherwise. The watcher sleeps by the second so that no
    # `sleep` is left holding the step's output open.
    local seconds="$1" pid watcher status; shift
    "$@" & pid=$!
    ( for _ in $(seq 1 "${seconds}"); do sleep 1; kill -0 "${pid}" 2>/dev/null || exit 0; done; kill "${pid}" 2>/dev/null ) & watcher=$!
    wait "${pid}"; status=$?
    kill "${watcher}" 2>/dev/null; wait "${watcher}" 2>/dev/null
    [ "${status}" -lt 128 ] || echo "(ended after ${seconds} s)" >&2
    return "${status}"
}

pids_of() { pgrep -x "$1" || true; }

stop_programs() {
    local pid name
    limited 15 osascript -e "tell application id \"${BUNDLE_ID}\" to quit" >/dev/null 2>&1 || true
    sleep 3
    launchctl bootout "gui/$(id -u)/${ENGINE_LABEL}" >/dev/null 2>&1 || true
    for name in Pacer pacerd PacerWidgets; do
        for pid in $(pids_of "${name}"); do kill "${pid}" 2>/dev/null || true; done
    done
    sleep 2
    for name in Pacer pacerd PacerWidgets; do
        for pid in $(pids_of "${name}"); do kill -9 "${pid}" 2>/dev/null || true; done
    done
}

tails() {
    echo "---- app log (${APP_LOG}), last 80 lines"
    tail -n 80 "${APP_LOG}" 2>/dev/null || echo "(none)"
    echo "---- engine, last 80 lines of what it wrote"
    local file
    while IFS= read -r file; do
        echo "-- ${file}"; tail -n 80 "${file}"
    done < <(find "${HOME}/Library/Application Support/pacer-core" "${HOME}/Library/Logs/Pacer" \
                  -maxdepth 2 -type f \( -name '*.log' -o -name '*.err' \) ! -name 'Pacer.err.log' 2>/dev/null)
    echo "---- the unified log of Sparkle and the engine, last 15 minutes"
    log show --last 15m --style compact \
        --predicate 'process == "Pacer" OR process == "pacerd" OR process == "Autoupdate" OR process == "Updater" OR process == "PacerWidgets"' \
        2>/dev/null | grep -iE 'update|sparkle|install|error|fault|crash|terminat' | tail -n 80 || true
    echo "---- feed server"
    cat "${WORK}/server.log" 2>/dev/null || true
}

tidy() {
    # tidy <what> <command...>: one thing taken away, named, and given 30 s.
    local what="$1"; shift
    echo "  - ${what}"
    limited 30 "$@" >/dev/null 2>&1
}

cleanup() {
    local status=$?
    trap - EXIT
    set +e
    if [ "${failures}" != 0 ] || [ "${status}" != 0 ]; then tails; fi
    say "taking away what this made"
    if [ -n "${server_pid}" ]; then tidy "the feed server" kill "${server_pid}"; fi
    tidy "the programs" stop_programs
    if [ -n "${hosts_saved}" ] && [ -f "${hosts_saved}" ]; then
        tidy "/etc/hosts" sudo -n cp "${hosts_saved}" /etc/hosts
        tidy "the name cache" sudo -n dscacheutil -flushcache
    fi
    if [ -n "${cert_trusted}" ]; then tidy "the trusted certificate" sudo -n security remove-trusted-cert -d "${cert_trusted}"; fi
    tidy "telemetry setting" launchctl unsetenv PACER_TELEMETRY
    tidy "the old DMG's mount" hdiutil detach "${WORK}/mnt-old" -force
    tidy "the app and its data" rm -rf "${APP}" "${GROUP_DIR}" "${HOME}/.claude" "${HOME}/code" "${HOME}/.claude-swap-backup" \
        "${HOME}/Library/Application Support/pacer-core" "${HOME}/Library/Logs/Pacer" \
        "${HOME}/Library/Caches/${BUNDLE_ID}" "${HOME}/Library/Preferences/${BUNDLE_ID}.plist"
    tidy "its defaults" defaults delete "${BUNDLE_ID}"
    tidy "the work folder" rm -rf "${WORK}"
    echo "  taken away"
    exit "${status}"
}
trap cleanup EXIT
# A cancelled or timed out job still takes everything away and prints the logs.
trap 'exit 143' TERM INT

check() {
    # check <description> <command...>: one line, ok or FAIL, whatever the command printed after it.
    local what="$1" output status; shift
    output="$("$@" 2>&1)"; status=$?
    if [ "${status}" = 0 ]; then echo "ok    ${what}"; else echo "FAIL  ${what}"; failures=$((failures + 1)); fi
    if [ -n "${output}" ]; then sed 's/^/        /' <<<"${output}"; fi
}

# ---- 0. where it runs, and from which release

say "the runner"
sw_vers | sed 's/^/  /'
if ! secrets_in_reach; then die "a secret of the release is in reach of this step"; fi
echo "  no secret of the release is in reach"

if [ -z "${FROM}" ]; then
    # The page of the newest release answers with a redirect to its tag: no API, no token.
    FROM="$(curl -fsSI --max-time 30 "https://github.com/${GITHUB_REPOSITORY:?}/releases/latest" \
        | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/v##p' | head -1)"
    [ -n "${FROM}" ] || die "could not find the newest release of ${GITHUB_REPOSITORY}"
fi
say "from ${FROM} to ${NEW_VERSION} (build ${NEW_BUILD})"

# ---- 1. the published release, before the network is closed

OLD_DMG="${WORK}/Pacer-${FROM}.dmg"
curl -fsSL --retry 3 --max-time 600 -o "${OLD_DMG}" \
    "https://github.com/${GITHUB_REPOSITORY}/releases/download/v${FROM}/Pacer-${FROM}.dmg" \
    || die "could not download Pacer-${FROM}.dmg from the release v${FROM}"
echo "  $(stat -f %z "${OLD_DMG}") bytes, sha256 $(shasum -a 256 "${OLD_DMG}" | cut -d' ' -f1)"

# ---- 2. a home, and what a person set

say "an invented history in this home"
history_said="$(python3 -I "${REPO_ROOT}/bin/dev-invented.py" "${WORK}/invented" --into-home --days 45)" \
    || die "the invented history failed"
echo "  ${history_said}"
EXPECTED_REQUESTS="$(printf '%s' "${history_said}" | sed -n 's/^\([0-9][0-9]*\) invented answers.*/\1/p')"
[ -n "${EXPECTED_REQUESTS}" ] || die "no count of answers in: ${history_said}"

# What 0.9 keeps in the App Group's plist, written before it has ever started, so that its first read
# finds it: an alert for a day that cost DAY_COST_USD, and alerts on.
mkdir -p "${GROUP_DIR}/Library/Preferences"
PREFS="${GROUP_DIR}/Library/Preferences/${GROUP_ID}.plist"
# Key names have dots in them, which plutil takes for a path.
python3 -I - "${PREFS}" "${DAY_COST_USD}" <<'PY'
import plistlib, sys
with open(sys.argv[1], "wb") as out:
    plistlib.dump({"pacer.notifications.enabled": True, "pacer.notifications.dailyCost": True,
                   "pacer.notifications.dailyCostThreshold": float(sys.argv[2])}, out, fmt=plistlib.FMT_BINARY)
PY
# The dashboard stays closed from the first start, which is what lets the install policy see "no window".
defaults write "${BUNDLE_ID}" PacerMainWindowWasOpen -bool NO

# ---- 3. no way out

say "no request of this is counted as a person's Mac"
extra_hosts=""
for var in "${CORE_SENTRY_DSN:-}" "${CORE_POSTHOG_HOST:-}"; do
    host="$(printf '%s' "${var}" | sed -E 's#^[a-z]+://([^@/]*@)?([^/:]+).*#\2#')"
    case "${host}" in ''|*[!A-Za-z0-9.-]*) ;; *) extra_hosts="${extra_hosts} ${host}" ;; esac
done
hosts_saved="${WORK}/hosts.saved"
cp /etc/hosts "${hosts_saved}"
{
    echo
    for host in ${BLOCKED_HOSTS} ${extra_hosts}; do echo "127.0.0.1 ${host}"; done
} | sudo -n tee -a /etc/hosts >/dev/null || die "could not edit /etc/hosts"
sudo -n dscacheutil -flushcache
launchctl setenv PACER_TELEMETRY off
launchctl setenv DO_NOT_TRACK 1
export PACER_TELEMETRY=off DO_NOT_TRACK=1
for host in ${BLOCKED_HOSTS}; do
    if curl -s --max-time 4 -o /dev/null "https://${host}/"; then die "${host} still answers"; fi
done
echo "  blocked: ${BLOCKED_HOSTS}${extra_hosts}"

# ---- 4. the appcast, over https, under a certificate of this runner

say "the appcast at https://localhost:${PORT}/"
mkdir -p "${WORK}/feed"
cp "${NEW_DMG}" "${WORK}/feed/Pacer-${NEW_VERSION}.dmg"
cat > "${WORK}/cert.conf" <<'EOF'
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = localhost
[v3]
subjectAltName = DNS:localhost,IP:127.0.0.1
extendedKeyUsage = serverAuth
keyUsage = digitalSignature,keyEncipherment
basicConstraints = critical,CA:FALSE
EOF
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -config "${WORK}/cert.conf" \
    -keyout "${WORK}/key.pem" -out "${WORK}/cert.pem" 2>/dev/null || die "no certificate"
sudo -n security add-trusted-cert -d -r trustRoot -p ssl -k /Library/Keychains/System.keychain "${WORK}/cert.pem" \
    || die "could not trust the certificate"
cert_trusted="${WORK}/cert.pem"

pubdate="$(LC_TIME=en_US.UTF-8 date -u +"%a, %d %b %Y %H:%M:%S +0000")"
cat > "${WORK}/feed/appcast.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>Pacer</title>
    <item>
      <title>Pacer ${NEW_VERSION}</title>
      <pubDate>${pubdate}</pubDate>
      <sparkle:version>${NEW_BUILD}</sparkle:version>
      <sparkle:shortVersionString>${NEW_VERSION}</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>15.0</sparkle:minimumSystemVersion>
      <enclosure url="https://localhost:${PORT}/Pacer-${NEW_VERSION}.dmg" length="${LENGTH}" type="application/octet-stream" sparkle:edSignature="${SIGNATURE}"/>
    </item>
  </channel>
</rss>
EOF
python3 -I -c 'import sys, xml.dom.minidom as m; m.parse(sys.argv[1])' "${WORK}/feed/appcast.xml" || die "the appcast is not XML"

cat > "${WORK}/serve.py" <<'EOF'
# serve.py DIR PORT CERT KEY: DIR over https on localhost, each request on a line of stdout.
import http.server, ssl, sys
directory, port, cert, key = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=directory, **kwargs)
    def log_message(self, fmt, *args):
        print(self.log_date_time_string(), self.client_address[0], fmt % args, flush=True)
server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(cert, key)
server.socket = context.wrap_socket(server.socket, server_side=True)
server.serve_forever()
EOF
: > "${WORK}/server.log"
python3 -I -u "${WORK}/serve.py" "${WORK}/feed" "${PORT}" "${WORK}/cert.pem" "${WORK}/key.pem" >> "${WORK}/server.log" 2>&1 &
server_pid=$!
served=no
for _ in $(seq 1 50); do
    if curl -fsS --cacert "${WORK}/cert.pem" -o "${WORK}/appcast.fetched" "https://localhost:${PORT}/appcast.xml" 2>/dev/null; then served=yes; break; fi
    sleep 0.2
done
[ "${served}" = yes ] || die "the feed server did not come up"
# What the system trusts, as Sparkle asks it (no --cacert).
/usr/bin/curl -fsS -o /dev/null "https://localhost:${PORT}/appcast.xml" || die "the system does not trust the certificate"
echo "  served and trusted; archive ${LENGTH} bytes"
: > "${WORK}/server.log"

# ---- 5. the published release, installed and counting

say "installing ${FROM}"
mkdir -p "${WORK}/mnt-old"
hdiutil attach -nobrowse -readonly -mountpoint "${WORK}/mnt-old" "${OLD_DMG}" >/dev/null || die "could not open the old DMG"
rm -rf "${APP}"
ditto "${WORK}/mnt-old/Pacer.app" "${APP}" || die "could not copy the old app"
hdiutil detach "${WORK}/mnt-old" >/dev/null
plist() { /usr/libexec/PlistBuddy -c "Print :$1" "${APP}/Contents/Info.plist" 2>/dev/null; }
[ "$(plist CFBundleShortVersionString)" = "${FROM}" ] || die "the app in the DMG is $(plist CFBundleShortVersionString), not ${FROM}"
OLD_BUILD="$(plist CFBundleVersion)"
echo "  Pacer ${FROM}, build ${OLD_BUILD}, new build ${NEW_BUILD}"
[ "${NEW_BUILD}" -gt "${OLD_BUILD}" ] 2>/dev/null || die "the new build ${NEW_BUILD} is not above ${OLD_BUILD}: Sparkle would not offer it"
# Sparkle takes this before the one in the app.
defaults write "${BUNDLE_ID}" SUFeedURL "https://localhost:${PORT}/appcast.xml"
HAS_USAGE=no
[ -x "${APP}/Contents/MacOS/pacerd" ] && HAS_USAGE=yes

mkdir -p "${HOME}/Library/Logs/DiagnosticReports"
touch "${WORK}/began"
open -g "${APP}"
LAUNCHED=$SECONDS
for _ in $(seq 1 60); do [ -n "$(pids_of Pacer)" ] && break; sleep 1; done
[ -n "$(pids_of Pacer)" ] || { echo "FAIL  ${FROM} does not start"; failures=$((failures + 1)); exit 1; }
echo "  running, pid $(pids_of Pacer)"

# ---- 6. what it has counted

# A URI: the folder's name has a space in it.
STORE_URI="file:${STORE// /%20}?mode=ro"
sql() { sqlite3 -readonly "${STORE_URI}" "$@"; }
old_totals() { sql -separator '|' "select ZDATE, ZMODEL, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS, ZTOTALCOSTUSD from ZDAILYAGGREGATE order by 1, 2" 2>/dev/null; }

say "waiting for ${FROM} to count the history (${EXPECTED_REQUESTS} answers)"
counted=no
now="" before_now="" steady=0
for i in $(seq 1 150); do
    sleep 2
    if [ "${HAS_USAGE}" = yes ]; then
        now="$(limited 60 "${APP}/Contents/MacOS/pacerd" usage all --json 2>/dev/null | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["total"]["requests"])' 2>/dev/null || true)"
    else
        now="$(sql 'select count(*) from ZTOKENSAMPLE' 2>/dev/null || true)"
        # The roll-ups come after the samples: wait for them to stop changing too.
        now="${now}/$(old_totals | md5)"
    fi
    [ "${now%%/*}" = "${EXPECTED_REQUESTS}" ] && [ "${now}" = "${before_now}" ] && { counted=yes; break; }
    # Not the count we invented, but nothing changes any more: the checks below say what differs.
    if [ "${now}" = "${before_now}" ] && [ "${now%%/*}" != "" ] && [ "${now%%/*}" != 0 ]; then steady=$((steady + 1)); else steady=0; fi
    [ "${steady}" -ge 20 ] && { counted=steady; break; }
    before_now="${now}"
done
OLD_REQUESTS="${now%%/*}"
echo "  counted: ${OLD_REQUESTS:-nothing} answers, waited $((i * 2)) s${counted:+ (${counted})}"
if [ "${counted}" = no ]; then echo "FAIL  ${FROM} did not count the history"; failures=$((failures + 1)); exit 1; fi
if [ "${OLD_REQUESTS}" != "${EXPECTED_REQUESTS}" ]; then echo "  note: ${FROM} counted ${OLD_REQUESTS} of the ${EXPECTED_REQUESTS} invented answers"; fi

if [ "${HAS_USAGE}" = yes ]; then
    limited 120 "${APP}/Contents/MacOS/pacerd" usage all --by day,model --json > "${WORK}/before.json" || { echo "FAIL  no totals from ${FROM}"; failures=$((failures + 1)); exit 1; }
    BEFORE_KIND=usage
else
    old_totals > "${WORK}/before.tsv"
    [ -s "${WORK}/before.tsv" ] || { echo "FAIL  no totals in ${FROM}'s store"; failures=$((failures + 1)); exit 1; }
    BEFORE_KIND=store
    echo "  $(wc -l < "${WORK}/before.tsv" | tr -d ' ') rows of (day, model) in its store"
fi
STORE_SAMPLES_BEFORE="$(sql 'select count(*) from ZTOKENSAMPLE' 2>/dev/null || echo none)"
STORE_DAILY_BEFORE="$(sql 'select count(*) from ZDAILYAGGREGATE' 2>/dev/null || echo none)"
echo "  store: ${STORE_SAMPLES_BEFORE} samples, ${STORE_DAILY_BEFORE} daily rows"

# ---- 7. the update, with nobody clicking

say "waiting for it to update itself (idle install: no window, ten quiet minutes)"
installed_build() { /usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "${APP}/Contents/Info.plist" 2>/dev/null || echo none; }
update_lines() { grep -E '\[Update\]' "${APP_LOG}" 2>/dev/null || true; }
how=idle
quit_at=""
shown=0
while [ "$(installed_build)" != "${NEW_BUILD}" ]; do
    waited=$((SECONDS - LAUNCHED))
    if [ -z "${quit_at}" ] && [ "${waited}" -ge "${IDLE_WAIT}" ]; then
        if grep -qE 'downloaded|installing' <<<"$(update_lines)"; then
            echo "  ${waited} s and not installed, but downloaded: quitting it with the quit Apple event"
            osascript -e "tell application id \"${BUNDLE_ID}\" to quit" || true
            how=quit; quit_at=${SECONDS}
        else
            echo "  ${waited} s and nothing downloaded: no way left that is not a click"
            echo "FAIL  ${FROM} did not update itself"; failures=$((failures + 1))
            update_lines | tail -n 20 | sed 's/^/        /'
            exit 1
        fi
    fi
    if [ -n "${quit_at}" ] && [ $((SECONDS - quit_at)) -ge "${QUIT_WAIT}" ]; then
        echo "FAIL  quit, and still not installed after ${QUIT_WAIT} s"; failures=$((failures + 1))
        update_lines | tail -n 20 | sed 's/^/        /'
        exit 1
    fi
    if [ $((waited / 60)) -gt "${shown}" ]; then
        shown=$((waited / 60)); echo "  ${waited} s: $(update_lines | tail -n 1)"
    fi
    sleep 5
done
echo "  installed ${NEW_VERSION} after $((SECONDS - LAUNCHED)) s, by: ${how}"
if [ "${how}" = idle ]; then
    echo "  how: by itself, nobody clicking, no window, no quit"
else
    echo "  how: the quit Apple event, which Sparkle installs at"
fi
HANGS_AT="$(wc -l < "${APP_LOG}" | tr -d ' ')"
update_lines | tail -n 12 | sed 's/^/  | /'

# ---- 8. the new one, with the old one's data

say "waiting for ${NEW_VERSION} to run"
for _ in $(seq 1 90); do [ -n "$(pids_of Pacer)" ] && break; sleep 1; done
if [ -z "$(pids_of Pacer)" ]; then
    # Sparkle relaunches after an update by itself, but after a quit it does not always.
    echo "  not running: opening it, as a person would"
    open -g "${APP}"
    for _ in $(seq 1 60); do [ -n "$(pids_of Pacer)" ] && break; sleep 1; done
fi
healthz() { curl -s -m 5 --unix-socket "${SOCKET}" http://localhost/healthz; }
for _ in $(seq 1 90); do
    [[ "$(healthz)" == ok* ]] && break
    sleep 1
done

new_usage() { limited 120 "${APP}/Contents/MacOS/pacerd" usage all --by day,model --json; }
new_counts() { new_usage 2>/dev/null | python3 -I -c 'import json,sys; d=json.load(sys.stdin); print(d["total"]["requests"], d.get("up_to_date"))' 2>/dev/null; }
got=""
counting_until=$((SECONDS + 150))
while [ "${SECONDS}" -lt "${counting_until}" ]; do
    got="$(new_counts || true)"
    [ "${got}" = "${OLD_REQUESTS} True" ] && break
    sleep 3
done
echo "  the engine counts: ${got:-nothing}"
new_usage > "${WORK}/after.json" 2>"${WORK}/after.err" || true

cat > "${WORK}/compare.py" <<'EOF'
# compare.py KIND BEFORE AFTER.json: the totals by day and model of the old app and of the new one.
# Tokens have to be the same. Cost has to be, where both are the same program; from 0.9 it is told.
import json, sys
kind, before, after = sys.argv[1:4]
fields = ["input_tokens", "output_tokens", "cache_read_tokens", "cache_write_5m_tokens", "cache_write_1h_tokens"]
old = {}
if kind == "store":
    for line in open(before):
        day, model, *numbers = line.rstrip("\n").split("|")
        old[(day, model)] = dict(zip(fields + ["cost_usd"], [int(n) for n in numbers[:5]] + [float(numbers[5])]))
else:
    for row in json.load(open(before))["rows"]:
        old[(row["day"], row["model"])] = {f: row.get(f) or 0 for f in fields} | {"cost_usd": row.get("cost_usd") or 0.0}
new = {}
try:
    rows = json.load(open(after))["rows"]
except Exception as why:
    print("no totals from the new one:", why); sys.exit(1)
for row in rows:
    new[(row["day"], row["model"])] = {f: row.get(f) or 0 for f in fields} | {"cost_usd": row.get("cost_usd") or 0.0}
bad = []
for key in sorted(set(old) | set(new)):
    a, b = old.get(key), new.get(key)
    if a is None or b is None:
        bad.append(f"{key[0]} {key[1]}: only in the {'new' if a is None else 'old'} one")
        continue
    for f in fields:
        if a[f] != b[f]:
            bad.append(f"{key[0]} {key[1]} {f}: old {a[f]}, new {b[f]}")
    if kind == "usage" and abs(a["cost_usd"] - b["cost_usd"]) > 1e-6:
        bad.append(f"{key[0]} {key[1]} cost_usd: old {a['cost_usd']}, new {b['cost_usd']}")
cost_old = sum(v["cost_usd"] for v in old.values()); cost_new = sum(v["cost_usd"] for v in new.values())
print(f"{len(old)} (day, model) rows before, {len(new)} after; cost {cost_old:.4f} then {cost_new:.4f}"
      + ("" if kind == "usage" else " (0.9 and 1.0 price alike only where nothing differs on purpose: told, not checked)"))
for line in bad[:15]:
    print("  differs:", line)
if len(bad) > 15:
    print(f"  … and {len(bad) - 15} more")
sys.exit(1 if bad else 0)
EOF

say "checks"
quiet_signed() { codesign --verify --deep --strict "${APP}" && codesign -dv "${APP}" 2>&1 | grep -E 'Authority=Developer ID Application|TeamIdentifier'; }
check "the bundle in /Applications is ${NEW_VERSION}, build ${NEW_BUILD}" \
    test "$(plist CFBundleShortVersionString)|$(plist CFBundleVersion)" = "${NEW_VERSION}|${NEW_BUILD}"
check "it is validly signed by Developer ID" quiet_signed
check "it is notarized (spctl)" bash -c "v=\$(spctl -a -vv '${APP}' 2>&1); echo \"\$v\"; echo \"\$v\" | grep -q 'source=Notarized Developer ID'"
# The ticket is stapled to the DMG, which covers the app inside (release.yml, "Sign + notarize DMG"); the
# app itself has none, and macOS asks Apple about it (spctl above).
check "the DMG it came from has its ticket stapled (stapler validate)" xcrun stapler validate "${NEW_DMG}"
check "the app runs" test -n "$(pids_of Pacer)"
check "the engine answers: $(healthz | head -1)" bash -c "curl -s -m 5 --unix-socket '${SOCKET}' http://localhost/healthz | grep -q '^ok'"
check "the engine is the new app's own program" bash -c "ps -axo command= | grep -F '${APP}/Contents/MacOS/pacerd' | grep -qv grep"
check "it counted the old history: ${OLD_REQUESTS} answers, as the old app did" test "${got:-}" = "${OLD_REQUESTS} True"
check "totals by day and model are the old app's (${BEFORE_KIND})" \
    python3 -I "${WORK}/compare.py" "${BEFORE_KIND}" "${WORK}/before.$([ "${BEFORE_KIND}" = usage ] && echo json || echo tsv)" "${WORK}/after.json"
run_import() {
    # What a person's Set Up runs. It can wait on the engine's own reading, so not for ever.
    limited 240 "${APP}/Contents/MacOS/pacerd" import mac-store >"${WORK}/import.log" 2>&1
    local status=$?
    tail -n 12 "${WORK}/import.log"
    return "${status}"
}
if [ "${BEFORE_KIND}" = store ]; then
    check "the old store is where it was, and holds what it did" test -f "${STORE}" \
        -a "$(sql 'select count(*) from ZTOKENSAMPLE' 2>/dev/null)" = "${STORE_SAMPLES_BEFORE}" \
        -a "$(sql 'select count(*) from ZDAILYAGGREGATE' 2>/dev/null)" = "${STORE_DAILY_BEFORE}"
    check "and still says the same by day and model" bash -c \
        "diff <(sqlite3 -readonly 'file:${STORE}?mode=ro' -separator '|' 'select ZDATE, ZMODEL, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS, ZTOTALCOSTUSD from ZDAILYAGGREGATE order by 1, 2') '${WORK}/before.tsv'"
    # What only 0.9 leaves behind: its store and its preferences, which Set Up takes in.
    check "what the person set is still in its preferences" python3 -I -c \
        'import plistlib, sys; d = plistlib.load(open(sys.argv[1], "rb")); sys.exit(0 if d.get("pacer.notifications.dailyCost") is True and d.get("pacer.notifications.dailyCostThreshold") == float(sys.argv[2]) else 1)' \
        "${PREFS}" "${DAY_COST_USD}"
    check "pacer import mac-store takes in the store and the alert, and says it is whole" run_import
    check "the alert for a day's cost is there, at ${DAY_COST_USD}" bash -c \
        "'${APP}/Contents/MacOS/pacerd' config get alert.day_cost | tee /dev/stderr | grep -q '${DAY_COST_USD}'"
fi
crash_reports() {
    local found
    found="$(find "${HOME}/Library/Logs/DiagnosticReports" /Library/Logs/DiagnosticReports -maxdepth 2 -type f \
        \( -name 'Pacer*' -o -name 'pacerd*' -o -name 'Sparkle*' -o -name 'Autoupdate*' -o -name 'Updater*' \) \
        ! -name '*.diag' -newer "${WORK}/began" 2>/dev/null)"
    [ -z "${found}" ] || { echo "${found}"; return 1; }
}
# A .diag is a resource report (CPU or disk writes), not a crash; it is told, with its head.
while IFS= read -r file; do
    echo "  resource report: ${file}"; head -n 12 "${file}" | sed 's/^/    | /'
done < <(find "${HOME}/Library/Logs/DiagnosticReports" /Library/Logs/DiagnosticReports -maxdepth 2 -type f \
    -name '*.diag' -newer "${WORK}/began" 2>/dev/null)
check "no crash report of Pacer, pacerd, the widgets or the updater" crash_reports
check "no [Hang] in the app's log since the update" bash -c \
    "! tail -n +${HANGS_AT} '${APP_LOG}' 2>/dev/null | grep -F '[Hang]'"
if grep -qF '[Hang]' "${APP_LOG}" 2>/dev/null; then echo "  (the old app's part of the log has $(grep -cF '[Hang]' "${APP_LOG}") [Hang] lines)"; fi
check "no key of the release came within reach" secrets_in_reach

echo
if [ "${failures}" = 0 ]; then
    say "the update from ${FROM} to ${NEW_VERSION}: every check held (installed by: ${how})"
    exit 0
fi
say "the update from ${FROM} to ${NEW_VERSION}: ${failures} check(s) failed (installed by: ${how})"
exit 1
