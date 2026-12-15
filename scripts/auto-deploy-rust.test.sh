#!/usr/bin/env bash
# Run: bash scripts/auto-deploy-rust.test.sh
# Runs scripts/auto-deploy-rust.sh against a throwaway git repo with fake build/deploy/sync/release/settings/website/job
# commands and a health file. No network; everything lives in one temp dir, $HOME included.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/auto-deploy-rust.sh"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }

gitq() { git -c user.name=t -c user.email=t@example.invalid "$@"; }
gitq init -q --bare "$t/origin.git"
gitq clone -q "$t/origin.git" "$t/push" 2> /dev/null
mkdir -p "$t/push/pokoin-rust" "$t/push/scripts/sql"
echo base > "$t/push/pokoin-rust/lib.rs"
echo base > "$t/push/README.md"
echo base > "$t/push/scripts/sql/001_base.sql"
gitq -C "$t/push" add -A
gitq -C "$t/push" commit -q -m c0
gitq -C "$t/push" branch -M main
gitq -C "$t/push" push -q origin main
gitq clone -q "$t/origin.git" "$t/work" 2> /dev/null

commit() { # file... : change those files, commit, push, print the sha (runs in a subshell: no counter)
  local f n
  n=$(gitq -C "$t/push" rev-list --count HEAD)
  for f in "$@"; do mkdir -p "$t/push/$(dirname "$f")"; echo "change $n" > "$t/push/$f"; done
  gitq -C "$t/push" add -A
  gitq -C "$t/push" commit -q -m "c$n"
  gitq -C "$t/push" push -q origin main
  gitq -C "$t/push" rev-parse HEAD
}

# fakes: each appends to $t/calls; the deploy publishes the sha it was built from to the health file
cat > "$t/build" << 'FAKE'
#!/usr/bin/env bash
echo "build $1" >> "$T/calls"
echo "$1" > "$T/built"
if [ -e "$T/refuse" ]; then echo "require-free-space: only 3 GB free. Not starting the build."; exit 1; fi
[ ! -e "$T/fail-build" ] || { echo "cargo test failed"; exit 1; }
FAKE
cat > "$t/deploy" << 'FAKE'
#!/usr/bin/env bash
echo "deploy" >> "$T/calls"
cp "$T/built" "$T/health"
FAKE
# the pi+overflow target's sync step: the overflow cases below assert that it is never called
cat > "$t/sync" << 'FAKE'
#!/usr/bin/env bash
echo "sync" >> "$T/calls"
cp "$T/built" "$T/overflow"
FAKE
cat > "$t/status" << 'FAKE'
#!/usr/bin/env bash
s=$(cat "$T/overflow"); h=$(cat "$T/health")
echo "rust release: releases/${s:0:12}, Pi: ${h:0:12}"
FAKE
chmod +x "$t/build" "$t/deploy" "$t/sync" "$t/status"

c0=$(gitq -C "$t/push" rev-parse HEAD)
echo "$c0" > "$t/health"
echo "$c0" > "$t/overflow"
: > "$t/calls"

run() { # args... : the script under test; sets rc and out
  # POKOIN_DEPLOY_DIR holds the website baseline and the nightly-job checkout, POKOIN_CT_DAILY_LOCK is that job's own
  # lock file: both default outside the temp dir (docs/AUTO_DEPLOY.md), so both are put here.
  rc=0
  out=$(T="$t" POKOIN_AUTODEPLOY_DIR="$t/state" POKOIN_AUTODEPLOY_REPO="$t/work" \
    POKOIN_DEPLOY_DIR="$t/home" POKOIN_CT_DAILY_LOCK="$t/job.lock" \
    BUILD_CMD="$t/build" DEPLOY_CMD="$t/deploy" DEPLOY_CWD="$t" SYNC_CMD="$t/sync" STATUS_CMD="$t/status" \
    HEALTH_URL="file://$t/health" HEALTH_WAIT_S=2 HEALTH_INTERVAL_S=1 bash "$script" "$@" 2>&1) || rc=$?
}
calls() { tr '\n' ',' < "$t/calls" | sed 's/,$//'; }
state_last() { awk -v s="$1" '$1 == s { l = $0 } END { print l }' "$t/state/state" 2> /dev/null || true; }
reset_calls() { : > "$t/calls"; }

# 1. pause stops it before anything else, even with new work waiting
sha=$(commit pokoin-rust/lib.rs)
mkdir -p "$t/state"
echo "owner is deploying by hand" > "$t/state/pause"
run
[ "$rc" = 0 ] || fail "pause: rc=$rc"
grep -q "paused" <<< "$out" || fail "pause: no message: $out"
grep -q "owner is deploying by hand" <<< "$out" || fail "pause: reason not printed"
[ ! -s "$t/calls" ] || fail "pause: ran $(calls)"
[ ! -e "$t/state/state" ] || fail "pause: wrote state"
run --status
grep -q "PAUSED" <<< "$out" || fail "status does not show the pause"
rm "$t/state/pause"
ok "pause file stops the run"

# 2. dry-run runs nothing and writes no state (it does not fetch, so fetch first)
gitq -C "$t/work" fetch -q origin
run --dry-run
[ "$rc" = 0 ] || fail "dry-run rc=$rc"
grep -q "decision: deploy" <<< "$out" || fail "dry-run plan: $out"
grep -q "pokoin-rust/lib.rs" <<< "$out" || fail "dry-run lists no changed path: $out"
[ ! -s "$t/calls" ] || fail "dry-run ran $(calls)"
[ ! -e "$t/state/state" ] || fail "dry-run wrote state"
ok "--dry-run prints the plan and runs nothing"

# 3. success: the three commands in order, then done
run
[ "$rc" = 0 ] || fail "success rc=$rc: $out"
[ "$(calls)" = "build $sha,deploy,sync" ] || fail "success order: $(calls)"
[ "$(state_last "$sha")" = "$sha done" ] || fail "success state: $(state_last "$sha")"
ok "success: build, deploy, sync in order, state done"
reset_calls

# 4. only a README change: skipped, nothing runs
sha=$(commit README.md)
run
[ "$rc" = 0 ] || fail "skip rc=$rc"
[ ! -s "$t/calls" ] || fail "skip ran $(calls)"
[[ "$(state_last "$sha")" == "$sha skipped"* ]] || fail "skip state: $(state_last "$sha")"
ok "no pokoin-rust change: skipped"

# 5. a scripts/sql change next to a Rust change: migration-pending, exit 3, no build
sql_sha=$(commit pokoin-rust/lib.rs scripts/sql/002_new.sql)
run
[ "$rc" = 3 ] || fail "migration rc=$rc: $out"
[ ! -s "$t/calls" ] || fail "migration ran $(calls)"
[ "$(state_last "$sql_sha")" = "$sql_sha failed migration-pending" ] || fail "migration state: $(state_last "$sql_sha")"
grep -q "scripts/sql/002_new.sql" <<< "$out" || fail "migration: files not listed: $out"
ok "scripts/sql change: failed migration-pending, exit 3, no build"

# 6. a failed sha is not retried
run
[ "$rc" = 0 ] || fail "no-retry rc=$rc"
[ ! -s "$t/calls" ] || fail "failed sha retried: $(calls)"
ok "a failed sha is not retried"

# 7. --ack-migrations allows exactly that sha
run --ack-migrations "$sql_sha"
[ "$rc" = 0 ] || fail "ack rc=$rc: $out"
run
[ "$rc" = 0 ] || fail "acked deploy rc=$rc: $out"
[ "$(calls)" = "build $sql_sha,deploy,sync" ] || fail "acked deploy: $(calls)"
[ "$(state_last "$sql_sha")" = "$sql_sha done" ] || fail "acked state: $(state_last "$sql_sha")"
reset_calls
other=$(commit pokoin-rust/lib.rs scripts/sql/003_other.sql)
run
[ "$rc" = 3 ] || fail "ack of another sha must not allow this one: rc=$rc"
[ ! -s "$t/calls" ] || fail "ack leaked to $other: $(calls)"
ok "--ack-migrations allows only that sha"

# 8. a failing build: failed build, deploy never called
# (the owner applied 003 and deployed $other by hand: the Pi now runs it, which moves the baseline)
echo "$other" > "$t/health"
echo "$other" > "$t/overflow"
touch "$t/fail-build"
bad=$(commit pokoin-rust/lib.rs)
run
[ "$rc" = 1 ] || fail "failing build rc=$rc: $out"
[ "$(calls)" = "build $bad" ] || fail "failing build ran $(calls)"
[ "$(state_last "$bad")" = "$bad failed build" ] || fail "failing build state: $(state_last "$bad")"
run
[ "$(calls)" = "build $bad" ] || fail "failed build was retried: $(calls)"
rm "$t/fail-build"
reset_calls
ok "failing build: failed, deploy not called, not retried"

# 9. a build the disk guard refuses is stalled and retried on the next trigger
touch "$t/refuse"
low=$(commit pokoin-rust/lib.rs)
run
[ "$rc" = 0 ] || fail "stalled rc=$rc: $out"
[[ "$(state_last "$low")" == "$low stalled"* ]] || fail "stalled state: $(state_last "$low")"
[ "$(calls)" = "build $low" ] || fail "stalled ran $(calls)"
rm "$t/refuse"
reset_calls
run
[ "$(calls)" = "build $low,deploy,sync" ] || fail "stalled sha not retried: $(calls)"
[ "$(state_last "$low")" = "$low done" ] || fail "retry state: $(state_last "$low")"
reset_calls
ok "disk-refused build: stalled, retried next trigger"

# 10. a second concurrent run exits without running
new=$(commit pokoin-rust/lib.rs)
exec 8> "$t/state/lock"
flock -n 8 || fail "test could not take the lock"
run
exec 8>&-
[ "$rc" = 0 ] || fail "concurrent rc=$rc"
grep -q "another run is going" <<< "$out" || fail "concurrent message: $out"
[ ! -s "$t/calls" ] || fail "concurrent ran $(calls)"
[ -z "$(state_last "$new")" ] || fail "concurrent wrote state"
ok "a second concurrent run exits without running"

# 11. verification: a deploy that never changes the health release fails at verify
cat > "$t/deploy" << 'FAKE'
#!/usr/bin/env bash
echo "deploy" >> "$T/calls"
FAKE
run
[ "$rc" = 1 ] || fail "verify rc=$rc: $out"
[ "$(state_last "$new")" = "$new failed verify" ] || fail "verify state: $(state_last "$new")"
ok "release header that never matches: failed verify"

# 12. no planning repo configured: exit 2, the clone command is printed, nothing runs, no state is created
reset_calls
rm -rf "$t/state2"
rc=0
out=$(T="$t" POKOIN_AUTODEPLOY_DIR="$t/state2" POKOIN_AUTODEPLOY_REPO="$t/no-such-clone" BUILD_CMD="$t/build" \
  DEPLOY_CMD="$t/deploy" DEPLOY_CWD="$t" SYNC_CMD="$t/sync" STATUS_CMD="$t/status" \
  POKOIN_DEPLOY_DIR="$t/home" POKOIN_CT_DAILY_LOCK="$t/job.lock" bash "$script" 2>&1) || rc=$?
[ "$rc" = 2 ] || fail "missing repo rc=$rc: $out"
grep -q "git clone .* $t/no-such-clone" <<< "$out" || fail "missing repo: no clone command: $out"
[ ! -e "$t/no-such-clone" ] || fail "missing repo: created the directory"
[ ! -s "$t/calls" ] || fail "missing repo ran $(calls)"
[ ! -e "$t/state2" ] || fail "missing repo created state"
ok "missing planning repo: exit 2 with the git clone command, nothing run"

# 13. executed from a path outside any git repo: needs the env, and then works
mkdir "$t/outside"
cp "$script" "$t/outside/pokoin-auto-deploy-rust"
rc=0
out=$(env -u POKOIN_AUTODEPLOY_REPO T="$t" POKOIN_AUTODEPLOY_DIR="$t/state2" BUILD_CMD="$t/build" DEPLOY_CMD="$t/deploy" \
  DEPLOY_CWD="$t" SYNC_CMD="$t/sync" STATUS_CMD="$t/status" POKOIN_DEPLOY_DIR="$t/home" \
  POKOIN_CT_DAILY_LOCK="$t/job.lock" bash "$t/outside/pokoin-auto-deploy-rust" 2>&1) || rc=$?
[ "$rc" = 2 ] || fail "outside repo without env rc=$rc: $out"
grep -q "POKOIN_AUTODEPLOY_REPO" <<< "$out" || fail "outside repo: no hint: $out"
[ ! -s "$t/calls" ] || fail "outside repo without env ran $(calls)"
[ ! -e "$t/state2" ] || fail "outside repo without env created state"
rc=0
out=$(T="$t" POKOIN_AUTODEPLOY_DIR="$t/state2" POKOIN_AUTODEPLOY_REPO="$t/work" HEALTH_URL="file://$t/health" \
  POKOIN_DEPLOY_DIR="$t/home" POKOIN_CT_DAILY_LOCK="$t/job.lock" \
  bash "$t/outside/pokoin-auto-deploy-rust" --dry-run 2>&1) || rc=$?
[ "$rc" = 0 ] || fail "outside repo with env rc=$rc: $out"
grep -q "decision:" <<< "$out" || fail "outside repo with env: no plan: $out"
ok "script runs from outside any git repo when the planning repo is given"

# 14. POKOIN_DEPLOY_TARGET=overflow: neither the Pi nor the sync is called, the overflow's release is the baseline
# (the fakes below keep every path of the run inside $t: no $HOME, no network — curl is faked on PATH)
mkdir -p "$t/bin" "$t/ov-deploy"
cat > "$t/bin/curl" << 'FAKE'
#!/usr/bin/env bash
# fake curl: answers with "$T/web_answer" ("<http code> <content type>") and records the url it was asked
url="" fmt=""
while [ $# -gt 0 ]; do
  case "$1" in
    -w) shift; fmt=$1 ;;
    -o) shift ;;
    --max-time|--retry|--connect-timeout|-m) shift ;;
    -*) ;;
    *) url=$1 ;;
  esac
  shift
done
[ -n "$url" ] || { echo "fake curl: no url in the arguments" >&2; exit 2; }
echo "$url" >> "$T/curls"
[ -f "$T/web_answer" ] || { echo "fake curl: no $T/web_answer to answer from" >&2; exit 6; }
if [[ "$fmt" == *content_type* ]]; then cat "$T/web_answer"; else awk '{print $1; exit}' "$T/web_answer"; fi
FAKE
cat > "$t/deploy-pi" << 'FAKE'
#!/usr/bin/env bash
echo "pi-deploy" >> "$T/calls"
echo "the Pi must not be a target" >&2
exit 1
FAKE
cat > "$t/env" << 'FAKE'
#!/usr/bin/env bash
echo env >> "$T/envcalls"
cat "$T/env_settings"
FAKE
cat > "$t/release" << 'FAKE'
#!/usr/bin/env bash
echo "release $1" >> "$T/calls"
cp "$T/built" "$T/overflow"
FAKE
cat > "$t/release-env" << 'FAKE'
#!/usr/bin/env bash
echo "release $1" >> "$T/calls"
cp "$T/built" "$T/overflow"
echo "PKN_PURCHASES=open" > "$T/env_settings"
FAKE
cat > "$t/web" << 'FAKE'
#!/usr/bin/env bash
echo "web $*" >> "$T/calls"
if [ "${1:-}" = --promote ]; then
  [ ! -e "$T/fail-promote" ] || { echo "fake publish-web: the promote failed" >&2; exit 1; }
  echo "Version $2 deployed at 100%"
  exit 0
fi
[ ! -e "$T/fail-upload" ] || { echo "fake publish-web: the upload failed" >&2; exit 1; }
printf 'Version ID: 11111111-2222-3333-4444-555555555555\n'
printf 'Version Preview URL: https://11111111-2222-3333-4444-555555555555.pokoin-web.workers.dev\n'
FAKE
cat > "$t/job" << 'FAKE'
#!/usr/bin/env bash
echo "job $1" >> "$T/calls"
[ ! -e "$T/fail-job" ] || { echo "fake checkout deploy: preflight failed" >&2; exit 1; }
FAKE
chmod +x "$t/bin/curl" "$t/deploy-pi" "$t/env" "$t/release" "$t/release-env" "$t/web" "$t/job"

# run_ov <state dir> [VAR=value ...]: the same world as run(), but the overflow target, with the settings,
# website and nightly-job steps faked too, and nothing read from $HOME. SYNC_CMD stays a fake that records, so
# a case can show that the overflow target never calls it.
run_ov() {
  local sd=$1
  shift
  printf 'PKN_PURCHASES=paused\nPKN_PAYOUTS=paused\n' > "$t/env_settings"
  : > "$t/envcalls"
  rc=0
  out=$(env T="$t" PATH="$t/bin:$PATH" POKOIN_AUTODEPLOY_DIR="$sd" POKOIN_AUTODEPLOY_REPO="$t/work" \
    POKOIN_DEPLOY_TARGET=overflow POKOIN_DEPLOY_DIR="$t/ov-deploy" POKOIN_WEB_VERSIONS_LOG="$t/ov-deploy/web-versions.tsv" \
    POKOIN_CT_DAILY_LOCK="$t/job.lock" \
    BUILD_CMD="$t/build" DEPLOY_CMD="$t/deploy-pi" DEPLOY_CWD="$t" SYNC_CMD="$t/sync" RELEASE_CMD="$t/release" \
    STATUS_CMD="$t/status" ENV_CMD="$t/env" WEB_CMD="$t/web" JOB_CMD="$t/job" JOB_DIR="$t/jobdir" \
    WEB_LIVE_URL="https://pokoin.com" \
    HEALTH_URL="file://$t/health" HEALTH_WAIT_S=2 HEALTH_INTERVAL_S=1 "$@" bash "$script" 2>&1) || rc=$?
}
st_last() { awk -v s="$2" '$1 == s { l = $0 } END { print l }' "$1/state" 2> /dev/null || true; }
# web_log <file> <sha>: a versions log as scripts/publish-web.sh writes it, with <sha> promoted
web_log() { printf '2026-01-01T00:00:00Z\t22222222-2222-2222-2222-222222222222\t%s\tpromoted\n' "$2" > "$1"; }

echo "$new" > "$t/overflow"
echo "$new" > "$t/health"
reset_calls
sha=$(commit pokoin-rust/lib.rs)
run_ov "$t/st-ov"
[ "$rc" = 0 ] || fail "overflow rc=$rc: $out"
[ "$(calls)" = "build $sha,release $sha" ] || fail "overflow ran $(calls): neither the Pi nor the sync may be a target"
if grep -q '^sync' "$t/calls"; then fail "overflow called SYNC_CMD: $(calls)"; fi
if grep -q '^pi-deploy' "$t/calls"; then fail "overflow called the Pi: $(calls)"; fi
grep -q "^release $sha$" "$t/calls" || fail "overflow: RELEASE_CMD was not called with the sha: $(calls)"
[ "$(wc -l < "$t/envcalls")" = 2 ] \
  || fail "overflow: ENV_CMD ran $(wc -l < "$t/envcalls") times, wanted once before the release and once after"
[ "$(st_last "$t/st-ov" "$sha")" = "$sha done" ] || fail "overflow state: $(st_last "$t/st-ov" "$sha")"
for want in "done api" "done settings" "skipped web" "skipped job"; do
  grep -q "$sha $want" "$t/st-ov/log/results.log" || fail "overflow results.log has no '$sha $want': $(cat "$t/st-ov/log/results.log")"
done
ok "overflow target: the Pi and the sync are never called, release <sha> is, four step lines"

# 15. the overflow's release cannot be read (its status prints a word, not a sha): failed no-baseline
echo "nez-k3s" > "$t/overflow"
reset_calls
sha=$(commit pokoin-rust/lib.rs)
run_ov "$t/st-nobase"
[ "$rc" = 2 ] || fail "unreadable overflow rc=$rc: $out"
[ "$(st_last "$t/st-nobase" "$sha")" = "$sha failed no-baseline" ] || fail "unreadable overflow state: $(st_last "$t/st-nobase" "$sha")"
grep -q "no-baseline" "$t/st-nobase/log/results.log" || fail "unreadable overflow: no results.log line"
[ ! -s "$t/calls" ] || fail "unreadable overflow ran $(calls)"
ok "overflow target with an unreadable release: failed no-baseline, nothing run"
echo "$sha" > "$t/overflow"

# 16. a PKN_ value the release step changed: failed settings, and the website step never runs
web_log "$t/ov-deploy/web-versions.tsv" "$new"
printf 'PKN_PURCHASES=paused\nPKN_PAYOUTS=paused\n' > "$t/env_settings"
: > "$t/curls"
reset_calls
sha=$(commit pokoin-rust/lib.rs market/src/x.js)
run_ov "$t/st-settings" RELEASE_CMD="$t/release-env"
[ "$rc" = 1 ] || fail "settings rc=$rc: $out"
[ "$(st_last "$t/st-settings" "$sha")" = "$sha failed settings" ] || fail "settings state: $(st_last "$t/st-settings" "$sha")"
if grep -q '^sync' "$t/calls"; then fail "settings: the overflow target called SYNC_CMD: $(calls)"; fi
if grep -q '^web ' "$t/calls"; then fail "settings: the website was called: $(calls)"; fi
if grep -q '^job ' "$t/calls"; then fail "settings: the nightly job was called: $(calls)"; fi
[ ! -s "$t/curls" ] || fail "settings: a url was asked anyway: $(cat "$t/curls")"
grep -q "PKN_PURCHASES" "$t/st-settings/log/$sha.log" || fail "settings: the values are not in the sha log"
ok "a changed PKN_ value: failed settings, no website call, no job call"
echo "$sha" > "$t/overflow"
reset_calls

# 17. website inputs changed and the preview fails: the version gets no traffic
web_log "$t/ov-deploy/web-versions.tsv" "$sha"
echo "404 text/plain" > "$t/web_answer"
: > "$t/curls"
reset_calls
sha=$(commit solid/src/y.js)
run_ov "$t/st-webpreview"
[ "$rc" = 1 ] || fail "web preview rc=$rc: $out"
[ "$(st_last "$t/st-webpreview" "$sha")" = "$sha failed web-preview" ] || fail "web preview state: $(st_last "$t/st-webpreview" "$sha")"
[ "$(grep -c '^web ' "$t/calls")" = 1 ] || fail "web preview: calls were $(calls), the upload alone was expected"
if grep -q -- '--promote' "$t/calls"; then fail "web preview: a failed preview was promoted: $(calls)"; fi
grep -q "workers.dev" "$t/curls" || fail "web preview: the preview was never asked: $(cat "$t/curls")"
if grep -q "pokoin.com" "$t/curls"; then fail "web preview: the live site was asked after a failed preview: $(cat "$t/curls")"; fi
[ "$(wc -l < "$t/curls")" = 1 ] || fail "web preview: it kept asking after the preview failed: $(cat "$t/curls")"
ok "website changed with a failing preview: failed web-preview, never promoted"
echo "$sha" > "$t/overflow"
reset_calls

# 18. website inputs unchanged since the promoted sha: no website call at all
web_log "$t/ov-deploy/web-versions.tsv" "$sha"
: > "$t/curls"
reset_calls
sha=$(commit pokoin-rust/lib.rs docs/z.md)
run_ov "$t/st-webnone"
[ "$rc" = 0 ] || fail "web unchanged rc=$rc: $out"
if grep -q '^web ' "$t/calls"; then fail "web unchanged: the website was called: $(calls)"; fi
[ ! -s "$t/curls" ] || fail "web unchanged: a url was asked: $(cat "$t/curls")"
grep -q "$sha skipped web" "$t/st-webnone/log/results.log" || fail "web unchanged: no skipped line: $(cat "$t/st-webnone/log/results.log")"
[ "$(st_last "$t/st-webnone" "$sha")" = "$sha done" ] || fail "web unchanged state: $(st_last "$t/st-webnone" "$sha")"
ok "website inputs unchanged: no publish-web call"
echo "$sha" > "$t/overflow"
reset_calls

# 19. the whole tail: the preview answers, the version is promoted, the live site answers, the job moves
gitq clone -q "$t/origin.git" "$t/jobdir" 2> /dev/null
gitq -C "$t/jobdir" checkout -q --detach "$sha"
web_log "$t/ov-deploy/web-versions.tsv" "$sha"
echo "200 text/html; charset=utf-8" > "$t/web_answer"
: > "$t/curls"
reset_calls
sha=$(commit pokoin-rust/lib.rs solid/src/w.js scripts/run-all-cardtrader-daily.sh)
run_ov "$t/st-tail"
[ "$rc" = 0 ] || fail "tail rc=$rc: $out"
[ "$(calls)" = \
  "build $sha,release $sha,web $sha,web --promote 11111111-2222-3333-4444-555555555555,job $sha" ] \
  || fail "tail order: $(calls)"
if grep -q '^sync' "$t/calls"; then fail "tail: the overflow target called SYNC_CMD: $(calls)"; fi
[ "$(st_last "$t/st-tail" "$sha")" = "$sha done" ] || fail "tail state: $(st_last "$t/st-tail" "$sha")"
grep -q "$sha done web" "$t/st-tail/log/results.log" || fail "tail: no done web line: $(cat "$t/st-tail/log/results.log")"
grep -q "$sha done job" "$t/st-tail/log/results.log" || fail "tail: no done job line: $(cat "$t/st-tail/log/results.log")"
for want in "https://pokoin.com/" "workers.dev/" "workers.dev/marketplace"; do
  grep -q "$want" "$t/curls" || fail "tail: $want was never asked: $(cat "$t/curls")"
done
ok "website and nightly job: upload, preview, promote, live check, job checkout"

# 20. a nightly job that fails: failed job, and the website is not published, because only the job changed
gitq -C "$t/jobdir" fetch -q origin 2> /dev/null
gitq -C "$t/jobdir" checkout -q --detach "$sha"
web_log "$t/ov-deploy/web-versions.tsv" "$sha"
touch "$t/fail-job"
reset_calls
sha=$(commit scripts/run-all-cardtrader-daily.sh)
run_ov "$t/st-job"
[ "$rc" = 1 ] || fail "job rc=$rc: $out"
[ "$(st_last "$t/st-job" "$sha")" = "$sha failed job" ] || fail "job state: $(st_last "$t/st-job" "$sha")"
grep -q "^job $sha$" "$t/calls" || fail "job: not called with the sha: $(calls)"
if grep -q '^web ' "$t/calls"; then fail "job: the website was published although its inputs did not change: $(calls)"; fi
grep -q "$sha skipped api" "$t/st-job/log/results.log" || fail "job: no skipped api line: $(cat "$t/st-job/log/results.log")"
ok "a failing nightly-job checkout: failed job"
rm "$t/fail-job"
echo "$sha" > "$t/overflow"
gitq -C "$t/jobdir" fetch -q origin 2> /dev/null
gitq -C "$t/jobdir" checkout -q --detach "$sha"
reset_calls

# 21. paused: nothing of the four steps runs
mkdir -p "$t/st-pause"
echo "owner is publishing by hand" > "$t/st-pause/pause"
run_ov "$t/st-pause"
[ "$rc" = 0 ] || fail "paused overflow rc=$rc"
[ ! -s "$t/calls" ] || fail "paused overflow ran $(calls)"
[ ! -s "$t/envcalls" ] || fail "paused overflow read the settings"
[ ! -e "$t/st-pause/state" ] || fail "paused overflow wrote state"
rm "$t/st-pause/pause"
ok "paused with the overflow target: no step runs"

# 22. a target that is neither of the two: exit 2, and nothing runs
reset_calls
run_ov "$t/st-target" POKOIN_DEPLOY_TARGET=pi
[ "$rc" = 2 ] || fail "bad target rc=$rc: $out"
grep -q "POKOIN_DEPLOY_TARGET=pi" <<< "$out" || fail "bad target: no clear message: $out"
[ ! -s "$t/calls" ] || fail "bad target ran $(calls)"
[ ! -e "$t/st-target/state" ] || fail "bad target wrote state"
ok "POKOIN_DEPLOY_TARGET=pi: exit 2 with a clear message"

# 23. the nightly job holds its own lock: the step is skipped with that reason, the run goes on and never waits.
# (A run that queued behind the lock would sit here until the test's own timeout; nothing in this case can free it.)
reset_calls
sha=$(commit pokoin-rust/lib.rs solid/src/v.js scripts/run-all-cardtrader-daily.sh)
exec 7> "$t/job.lock"
flock -n 7 || fail "test: could not hold the nightly job's lock"
run_ov "$t/st-joblock"
exec 7>&-
[ "$rc" = 0 ] || fail "busy job rc=$rc: $out"
if grep -q '^job ' "$t/calls"; then fail "busy job: JOB_CMD ran while the lock was held: $(calls)"; fi
grep -q "$sha skipped job" "$t/st-joblock/log/results.log" || fail "busy job: no skipped line: $(cat "$t/st-joblock/log/results.log")"
grep -q "nightly job running" "$t/st-joblock/log/$sha.log" || fail "busy job: the reason is not in the sha log: $(cat "$t/st-joblock/log/$sha.log")"
grep -q "$t/job.lock" "$t/st-joblock/log/$sha.log" || fail "busy job: the sha log does not name the lock file"
grep -q "$sha done web" "$t/st-joblock/log/results.log" || fail "busy job: the run did not go on: $(cat "$t/st-joblock/log/results.log")"
[ "$(st_last "$t/st-joblock" "$sha")" = "$sha done" ] || fail "busy job state: $(st_last "$t/st-joblock" "$sha")"
ok "a held nightly-job lock: skipped job with its reason, the run continues"
# the job checkout stays where it was: the skipped step moved nothing, so the next trigger runs it

echo "all auto-deploy-rust tests passed"
