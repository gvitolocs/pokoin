#!/usr/bin/env bash
# Run: bash scripts/publish-web-two-step.test.sh
# Proves the order scripts/publish-web.sh keeps for the two versions of one build: the upload makes the
# final version first and the files version second, the promote runs files -> wait -> final, a wait that
# stops leaves the files version live and never promotes the final one, a second promote finishes the job,
# a files id alone is refused, and a build with nothing new (or a version made before the two steps) still
# promotes in one step.
#
# Like scripts/deploy-gate-callers.test.sh: a throwaway bare origin + clone with copies of the real
# scripts, a fake `gh` answering from the recorded fixture, and a fake `wrangler` that only appends to a
# calls file. The live site is a directory served through the module's file:// origin: `versions upload`
# keeps the tree it was given and `versions deploy` copies that tree over the live directory, so a
# promote really changes what the next step reads. scripts/two-step-web-release.mjs is the real module;
# scripts/carry-web-release-chunks.mjs is a stand-in that copies the live chunks in and writes the
# manifest, re-exporting the real one so the two-step module reads the same manifest shape.
# Nothing here reaches the network.
#
# POKOIN_TWO_STEP_SHOW=1 prints the full output of the upload and of each promote.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
export POKOIN_CF_ENV_FILE="$t/no-such-cloudflare.env"
export UPLOADED="$t/uploaded" LIVE="$t/live"
mkdir -p "$UPLOADED"

fail() {
  echo "FAIL: $*" >&2
  if [ -f "$t/out" ]; then sed 's/^/  | /' "$t/out" >&2; fi
  exit 1
}
ok() { echo "ok: $*"; }
show() { if [ -n "${POKOIN_TWO_STEP_SHOW:-}" ]; then sed 's/^/  | /' "$t/out"; fi; }
gitq() { git -c user.name=t -c user.email=t@example.invalid -c core.hooksPath= "$@"; }
# A page naming these chunks, the way the build's shells do.
shell_of() { # <file> <chunk>...
  local at="$1"; shift
  { printf '<!doctype html><title>Pokoin</title>'
    for one in "$@"; do printf '<script type=module src=/market/s/%s></script>' "$one"; done
    printf '<p>Pokoin</p>\n'; } > "$at"
}

# ---- the live site ------------------------------------------------------------------------------------------
# Release oldrel, serving its chunks from four shells; /working.html names none of them.
mkdir -p "$LIVE/market/s"
for c in old-a.js old-b.js; do printf 'console.log("%s")\n' "$c" > "$LIVE/market/s/$c"; done
shell_of "$LIVE/index.html" old-a.js old-b.js
cp "$LIVE/index.html" "$LIVE/landing.html"
shell_of "$LIVE/market/index.html" old-a.js
cp "$LIVE/market/index.html" "$LIVE/market/app.html"
printf 'not a shell\n' > "$LIVE/working.html"
printf '{"version":1,"generated":"2026-12-29T10:00:00.000Z","releases":[{"release":"oldrel","files":["old-a.js","old-b.js"],"uploadedAt":"2026-12-29T10:00:00.000Z"}]}\n' \
  > "$LIVE/market/release-chunks.json"
cp -a "$LIVE" "$t/live-fresh"
restore_live() { rm -rf "$LIVE"; cp -a "$t/live-fresh" "$LIVE"; }
fresh_pair() {
  : > "$POKOIN_WEB_VERSIONS_LOG"
  rm -rf "$UPLOADED"
  mkdir -p "$UPLOADED"
  restore_live
  in_clone green bash scripts/publish-web.sh
  want_rc 0 "upload of a fresh pair"
  [ "$(grep -c 'versions upload' "$CALLS")" = 2 ] || fail "upload of a fresh pair: $(grep -c 'versions upload' "$CALLS") uploads, wanted 2"
}

# ---- throwaway origin + clone -------------------------------------------------------------------------------
gitq init -q --bare "$t/origin.git"
gitq clone -q "$t/origin.git" "$t/clone" 2> /dev/null
mkdir -p "$t/clone/scripts/lib" "$t/bin"
for f in publish-web.sh require-ci-green.sh ci-required-checks two-step-web-release.mjs; do
  cp "$here/$f" "$t/clone/scripts/$f"
done
cp "$here/lib/load-cf-env.sh" "$t/clone/scripts/lib/load-cf-env.sh"
cp "$here/lib/require-api-synced.sh" "$t/clone/scripts/lib/require-api-synced.sh"
cat > "$t/clone/scripts/build-web.sh" << 'STUB'
#!/usr/bin/env bash
echo build-web >> "$CALLS"
mkdir -p dist-web/market/s
# The new release's own chunks, or the live ones when the case builds a release that adds nothing.
for c in ${FAKE_BUILD_CHUNKS:-new-a.js new-b.js}; do printf 'console.log("%s")\n' "$c" > "dist-web/market/s/$c"; done
shell_of () { local at="$1"; shift; { printf '<!doctype html><title>Pokoin</title>'; for one in "$@"; do
  printf '<script type=module src=/market/s/%s></script>' "$one"; done; printf '<p>x</p>\n'; } > "$at"; }
shell_of dist-web/landing.html ${FAKE_BUILD_CHUNKS:-new-a.js new-b.js}
cp dist-web/landing.html dist-web/index.html
shell_of dist-web/market/index.html ${FAKE_BUILD_CHUNKS:-new-a.js}
cp dist-web/market/index.html dist-web/market/app.html
printf 'not a shell\n' > dist-web/working.html
STUB
chmod +x "$t/clone/scripts/build-web.sh"
cat > "$t/clone/scripts/carry-web-release-chunks.mjs" << STUB
// Re-export the real module (two-step-web-release.mjs reads its manifest helpers from it); run as a
// command, copy the live chunks into the build and write the manifest, which is what the carry does.
export * from '$here/carry-web-release-chunks.mjs';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const argv = process.argv.slice(2);
  const dist = path.resolve(argv[0]);
  const release = argv[argv.indexOf('--release') + 1];
  const dir = path.join(dist, 'market', 's');
  const own = fs.readdirSync(dir).sort();
  const liveChunks = path.join(process.env.LIVE, 'market', 's');
  for (const one of fs.readdirSync(liveChunks)) fs.copyFileSync(path.join(liveChunks, one), path.join(dir, one));
  const at = new Date().toISOString();
  let previous = [];
  const liveManifest = path.join(process.env.LIVE, 'market', 'release-chunks.json');
  if (fs.existsSync(liveManifest)) {
    previous = JSON.parse(fs.readFileSync(liveManifest, 'utf8')).releases || [];
  }
  fs.writeFileSync(path.join(dist, 'market', 'release-chunks.json'), JSON.stringify({
    version: 1, generated: at, releases: [{ release, files: own, uploadedAt: at }, ...previous],
  }) + '\n');
}
STUB
echo 'process.exit(0)' > "$t/clone/scripts/write-cloudflare-web-routing.mjs"
echo x > "$t/clone/README.md"
gitq -C "$t/clone" add -A
gitq -C "$t/clone" commit -q -m c0
gitq -C "$t/clone" branch -M main
gitq -C "$t/clone" push -q origin main 2> /dev/null
gitq -C "$t/clone" fetch -q origin
SHA="$(gitq -C "$t/clone" rev-parse HEAD)"
SHORT="${SHA:0:12}"

# ---- fakes --------------------------------------------------------------------------------------------------
FAKE_FINAL_ID=11111111-2222-3333-4444-555555555555
FAKE_FILES_ID=22222222-3333-4444-5555-666666666666
FAKE_OLDER_ID=33333333-4444-5555-6666-777777777777
export FAKE_FINAL_ID FAKE_FILES_ID FAKE_OLDER_ID
cat > "$t/gh" << 'FAKE'
#!/usr/bin/env bash
echo "$*" >> "$GH_CALLS"
filter=""; prev=""
for a in "$@"; do
  if [ "$prev" = "--jq" ]; then filter="$a"; fi
  prev="$a"
done
jq -r "$filter" "$FAKE_GH_FIXTURE"
FAKE
# Each upload message gets its own id, and the tree it was given is kept under $UPLOADED. A deploy
# copies that tree over the live directory: what the next step reads is then what that version serves.
cat > "$t/wrangler" << 'FAKE'
#!/usr/bin/env bash
echo "wrangler $*" >> "$CALLS"
case "$*" in
  "versions upload"*)
    message=""; prev=""
    for a in "$@"; do
      if [ "$prev" = "--message" ]; then message="$a"; fi
      prev="$a"
    done
    id="$FAKE_FINAL_ID"
    case "$message" in *" files") id="$FAKE_FILES_ID" ;; esac
    mkdir -p "$UPLOADED/$id"
    cp -r dist-web/. "$UPLOADED/$id/"
    echo "Worker wrangler.pokoin-web.jsonc has been created"
    echo "Version ID: $id"
    echo "Version Preview URL: https://$id.example.workers.dev"
    ;;
  "versions deploy"*)
    spec="$3"
    id="${spec%@100%}"
    if [ -n "${FAKE_DEPLOY_UPDATES:-1}" ] && [ -d "$UPLOADED/$id" ]; then
      cp -r "$UPLOADED/$id/." "$FAKE_DEPLOY_UPDATES_LIVE/"
    fi
    echo "Version $id is now deployed to 100% of traffic"
    ;;
  "versions list --name pokoin-web --json")
    jq -n --arg a "$FAKE_FINAL_ID" --arg b "$FAKE_FILES_ID" --arg c "$FAKE_OLDER_ID" \
      '[{id: $a}, {id: $b}, {id: $c}]'
    ;;
esac
FAKE
# Nothing may reach the network: this curl answers a file:// URL from the disk and refuses any http(s)
# one, so a call that would have gone out shows up as a failure. publish-web.sh itself never calls curl —
# the two steps read the live site through the module's own file:// origin instead.
cat > "$t/bin/curl" << 'FAKE'
#!/usr/bin/env bash
echo "curl $*" >> "$CALLS"
url=""
for a in "$@"; do
  case "$a" in
    file://* | http*) url="$a" ;;
  esac
done
case "$url" in
  file://*) [ -f "${url#file://}" ] && exec cat "${url#file://}" ;;
esac
exit 1
FAKE
chmod +x "$t/gh" "$t/wrangler" "$t/bin/curl"

add_repo_gate() {
  jq --arg c "$1" '.check_runs += [{id:200000000001,name:"repo-gate",status:"completed",conclusion:$c,app:{slug:"github-actions"}},{id:200000000002,name:"secret-gate",status:"completed",conclusion:"success",app:{slug:"github-actions"}},{id:200000000003,name:"js-gate",status:"completed",conclusion:"success",app:{slug:"github-actions"}}]' \
    "$here/testdata/check-runs/main-b757cc1a.json"
}
add_repo_gate success > "$t/fx-green.json"
add_repo_gate failure > "$t/fx-red.json"

export CALLS="$t/calls" GH_CALLS="$t/gh-calls" GH="$t/gh" WRANGLER="$t/wrangler"
export POKOIN_CI_LOG="$t/ci.log" POKOIN_CI_POLL_S=0.2 POKOIN_CI_WAIT_S=2 POKOIN_CI_MISSING_GRACE_S=1
export POKOIN_WEB_PUBLISH_LOCK="$t/publish.lock" POKOIN_WEB_VERSIONS_LOG="$t/versions.tsv"
export POKOIN_DEPLOY_DIR="$t/deploy" POKOIN_MIN_FREE_GB=0
export POKOIN_API_HEALTH_URL="file://$t/health.json" POKOIN_API_ALLOW_SINGLE_ORIGIN=1
export POKOIN_WEB_ORIGIN="file://$LIVE" FAKE_DEPLOY_UPDATES_LIVE="$LIVE"
export POKOIN_WEB_WAIT_MIN_S=0 POKOIN_WEB_WAIT_ROUNDS=2 POKOIN_WEB_TIMEOUT_S=30 POKOIN_WEB_CONCURRENCY=16
unset POKOIN_CI_OVERRIDE LANE_WORKER POKOIN_OPS_RECORD_CMD || true
printf '{"ok":true,"release":"%s"}\n' "$SHA" > "$t/health.json"
: > "$POKOIN_WEB_VERSIONS_LOG"

rc=0
in_clone() {
  rm -f "$CALLS" "$GH_CALLS"
  : > "$CALLS"
  rc=0
  (cd "$t/clone" && env FAKE_GH_FIXTURE="$t/fx-${1:-green}.json" PATH="$t/bin:$PATH" "${@:2}") > "$t/out" 2>&1 || rc=$?
}
want_rc() { [ "$rc" = "$1" ] || fail "$2: expected exit $1, got $rc"; }
has() { grep -qF -- "$1" "$t/out" || fail "$2: output lacks '$1'"; }
hasnt() { if grep -qF -- "$1" "$t/out"; then fail "$2: output has '$1'"; fi; }
called() { grep -qF -- "$1" "$CALLS" || fail "$2: '$1' was not called"; }
line_of() { grep -nF -- "$1" "$t/out" | head -1 | cut -d: -f1; }
row_kind() { awk -F'\t' -v id="$1" '$2 == id { print $4 }' "$POKOIN_WEB_VERSIONS_LOG" | tail -1; }

# ---- the upload makes a pair --------------------------------------------------------------------------------
in_clone green bash scripts/publish-web.sh
want_rc 0 "upload"
called "wrangler versions upload" "upload"
called "--message main $SHORT files" "upload: the files version was not offered"
[ "$(grep -c 'versions upload' "$CALLS")" = 2 ] || fail "upload: $(grep -c 'versions upload' "$CALLS") uploads, wanted 2"
first_msg="$(grep -m1 'versions upload' "$CALLS" | sed -E 's/.*--message //; s/ *$//')"
[ "$first_msg" = "main $SHORT" ] || fail "upload: the first upload was '$first_msg'; the version that takes traffic has to come first"
show
[ "$(row_kind "$FAKE_FINAL_ID")" = green ] || fail "upload: the final version is not recorded green: $(cat "$POKOIN_WEB_VERSIONS_LOG")"
[ "$(row_kind "$FAKE_FILES_ID")" = files-green ] || fail "upload: the files version is not recorded files-green: $(cat "$POKOIN_WEB_VERSIONS_LOG")"
grep -qP "^\S+\t-\t$SHA\tfiles-none$" "$POKOIN_WEB_VERSIONS_LOG" && fail "upload: a build with new files was marked files-none"
# What each version holds.
grep -qF 'old-a.js' "$UPLOADED/$FAKE_FILES_ID/index.html" || fail "upload: the files version does not serve the live shell"
grep -qF 'new-a.js' "$UPLOADED/$FAKE_FINAL_ID/index.html" || fail "upload: the final version does not serve the build's shell"
grep -qF 'old-a.js' "$UPLOADED/$FAKE_FILES_ID/market/app.html" || fail "upload: the files version swapped only one shell"
[ -f "$UPLOADED/$FAKE_FILES_ID/market/s/new-a.js" ] || fail "upload: the files version lacks the new file it exists to serve"
[ -f "$UPLOADED/$FAKE_FILES_ID/working.html" ] || fail "upload: a page that names no chunk was swapped"
cmp -s "$UPLOADED/$FAKE_FILES_ID/market/release-chunks.json" "$UPLOADED/$FAKE_FINAL_ID/market/release-chunks.json" \
  || fail "upload: the two versions record different release lists"
leftovers=("$UPLOADED/$FAKE_FILES_ID"/*-shells)
if [ -e "${leftovers[0]}" ]; then fail "upload: the shell sets were left inside the uploaded tree"; fi
ok "upload: the final version first with the build's shells, then the files version with the live ones and the same files"

# ---- the promote: files version, wait, final version --------------------------------------------------------
in_clone green bash scripts/publish-web.sh --promote "$FAKE_FINAL_ID"
want_rc 0 "promote"
has "adds files $POKOIN_WEB_ORIGIN does not answer yet, so the files version $FAKE_FILES_ID goes first" "promote: the pair"
called "wrangler versions deploy $FAKE_FILES_ID@100%" "promote: the files version"
called "wrangler versions deploy $FAKE_FINAL_ID@100%" "promote: the final version"
has "wait: every new file of main $SHORT answered 200" "promote: the wait"
show
deploy_files_line="$(line_of "Version $FAKE_FILES_ID is now deployed")"
wait_line="$(line_of 'wait: every new file')"
deploy_final_line="$(line_of "Version $FAKE_FINAL_ID is now deployed")"
if ! { [ -n "$deploy_files_line" ] && [ -n "$wait_line" ] && [ -n "$deploy_final_line" ] \
  && [ "$deploy_files_line" -lt "$wait_line" ] && [ "$wait_line" -lt "$deploy_final_line" ]; }; then
  fail "promote: the order is not files ($deploy_files_line) -> wait ($wait_line) -> final ($deploy_final_line)"
fi
[ "$(row_kind "$FAKE_FILES_ID")" = promoted-files ] || fail "promote: no promoted-files line for the files version"
[ "$(row_kind "$FAKE_FINAL_ID")" = promoted ] || fail "promote: no promoted line for the final version"
grep -qF 'new-a.js' "$LIVE/index.html" || fail "promote: the live site does not serve the final version's shells"
ok "promote: files version, then three rounds of the new files from the live site, then the final version"

# ---- a wait that stops leaves the files version live --------------------------------------------------------
fresh_pair
POKOIN_WEB_TIMEOUT_S=1 FAKE_DEPLOY_UPDATES="" in_clone green bash scripts/publish-web.sh --promote "$FAKE_FINAL_ID"
want_rc 1 "promote with a wait that stops"
called "wrangler versions deploy $FAKE_FILES_ID@100%" "promote with a wait that stops: the files version"
if grep -qF "versions deploy $FAKE_FINAL_ID@100%" "$CALLS"; then fail "promote with a wait that stops: the final version took traffic anyway"; fi
has "STOPPED: the files version $FAKE_FILES_ID is live" "promote with a wait that stops"
has "scripts/publish-web.sh --promote $FAKE_FINAL_ID" "promote with a wait that stops: what to do next"
show
[ "$(row_kind "$FAKE_FILES_ID")" = promoted-files ] || fail "promote with a wait that stops: the files version is not recorded"
[ "$(row_kind "$FAKE_FINAL_ID")" != promoted ] || fail "promote with a wait that stops: the final version was recorded promoted"
grep -qF 'old-a.js' "$LIVE/index.html" || fail "promote with a wait that stops: the live site moved off the old shells"
ok "promote with a wait that stops: exit 1, the files version live, the final version never deployed"

# ---- the second promote continues from there -----------------------------------------------------------------
in_clone green bash scripts/publish-web.sh --promote "$FAKE_FINAL_ID"
want_rc 0 "resumed promote"
called "wrangler versions deploy $FAKE_FINAL_ID@100%" "resumed promote: the final version"
has "wait: every new file of main $SHORT answered 200" "resumed promote: the wait"
show
ok "resumed promote: runs the wait again and finishes the promote"

# ---- a files id is never promoted on its own -----------------------------------------------------------------
in_clone green bash scripts/publish-web.sh --promote "$FAKE_FILES_ID"
want_rc 1 "promote the files version alone"
refused="$(grep -m1 'REFUSED' "$t/out" || true)"
[ -n "$refused" ] || fail "promote the files version alone: no refusal line"
has "scripts/publish-web.sh --promote $FAKE_FINAL_ID" "promote the files version alone: it should name the pair"
if grep -qF 'versions deploy' "$CALLS"; then fail "promote the files version alone: something was deployed"; fi
show
ok "promote the files version alone: exit 1, nothing deployed, the pair named"

# ---- a release that adds no file needs no pair ---------------------------------------------------------------
# Same commit, but its chunks are the live ones now, so a rebuild has nothing to add. The log starts
# empty because the pair recorded by the cases above belongs to a build this one is not.
: > "$POKOIN_WEB_VERSIONS_LOG"
FAKE_BUILD_CHUNKS="old-a.js old-b.js" in_clone green bash scripts/publish-web.sh
want_rc 0 "upload with nothing new"
has "two-step: files-version no" "upload with nothing new"
has "every file under /market/s that main $SHORT owns is already live" "upload with nothing new"
[ "$(grep -c 'versions upload' "$CALLS")" = 1 ] || fail "upload with nothing new: $(grep -c 'versions upload' "$CALLS") uploads, wanted 1"
grep -qP "^\S+\t-\t$SHA\tfiles-none$" "$POKOIN_WEB_VERSIONS_LOG" || fail "upload with nothing new: no files-none line"
show
POKOIN_WEB_WAIT_ROUNDS=1 in_clone green bash scripts/publish-web.sh --promote "$FAKE_FINAL_ID"
want_rc 0 "promote with nothing new"
has "added no file $POKOIN_WEB_ORIGIN lacked, so $FAKE_FINAL_ID is promoted in one step" "promote with nothing new"
[ "$(grep -c 'versions deploy' "$CALLS")" = 1 ] || fail "promote with nothing new: $(grep -c 'versions deploy' "$CALLS") deploys, wanted 1"
if grep -qF 'wait:' "$t/out"; then fail "promote with nothing new: a wait ran"; fi
show
ok "release that adds no file: one upload, a files-none line, a one-step promote"

# ---- an older version, and one made before the two steps ----------------------------------------------------
printf '2026-12-01T00:00:00Z\t%s\t%s\tgreen\n' "$FAKE_OLDER_ID" "$SHA" > "$t/v-old.tsv"
printf '2026-12-01T00:00:01Z\t%s\t%s\tpromoted\n' "$FAKE_OLDER_ID" "$SHA" >> "$t/v-old.tsv"
POKOIN_WEB_VERSIONS_LOG="$t/v-old.tsv" in_clone green bash scripts/publish-web.sh --promote "$FAKE_OLDER_ID"
want_rc 0 "rollback"
called "wrangler versions deploy $FAKE_OLDER_ID@100%" "rollback"
has "no files version is recorded for this build" "rollback"
[ "$(grep -c 'versions deploy' "$CALLS")" = 1 ] || fail "rollback: $(grep -c 'versions deploy' "$CALLS") deploys, wanted 1"
if grep -qF 'wait:' "$t/out"; then fail "rollback: a wait ran, so a rollback would not be as fast as before"; fi
show
ok "rollback to a version with no pair: one deploy, no wait"

# ---- the gate still decides both versions ----------------------------------------------------------------------
in_clone red bash scripts/publish-web.sh
want_rc 1 "upload with CI red"
has "require-ci-green: REFUSED" "upload with CI red"
if grep -qF 'wrangler' "$CALLS"; then fail "upload with CI red: wrangler was called"; fi
printf '2026-12-01T00:00:00Z\t%s\t%s\tgreen\n' "$FAKE_FINAL_ID" "$SHA" > "$t/v-pair.tsv"
printf '2026-12-01T00:00:01Z\t%s\t%s\tfiles-green\n' "$FAKE_FILES_ID" "$SHA" >> "$t/v-pair.tsv"
printf '2026-12-01T00:00:02Z\t%s\t%s\tpromoted\n' "$FAKE_OLDER_ID" "$SHA" >> "$t/v-pair.tsv"
POKOIN_WEB_VERSIONS_LOG="$t/v-pair.tsv" in_clone red bash scripts/publish-web.sh --promote "$FAKE_FINAL_ID"
want_rc 0 "promote of a pair with the gate counting both"
has "publish-web: 2 of 3 retained versions were uploaded through the gate" "promote: files rows must count"
if [ -e "$GH_CALLS" ]; then fail "promote: the gate was called for a promotion"; fi
show
ok "gate: a red CI still refuses the upload of a pair, and both kinds count as gated"

echo "all publish-web two-step tests passed"
