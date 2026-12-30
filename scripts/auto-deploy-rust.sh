#!/usr/bin/env bash
# Automatic deploy of Pokoin from origin/main (docs/AUTO_DEPLOY.md). Built switched off:
# nothing runs it until the owner enables deploy/systemd/pokoin-rust-auto-deploy.{service,timer}.
#
# Newest main only: commits that landed meanwhile are coalesced into the tip, and a commit that lands during a
# run gets one more round when this one ends. One run at a time (flock). A sha that failed is never retried by
# itself; the next main commit starts afresh. A deploy never goes out when scripts/sql/ changed in the range:
# migrations are applied by hand first (exit 3).
#
# Four steps, in this order, one state line per result in log/results.log: the API (build, then — with the default
# target — the Pi and the overflow sync, and with POKOIN_DEPLOY_TARGET=overflow scripts/nezopt-k3s.sh release in their
# place, then verify), the settings guard (the deployment's PKN_* values must not move), the website
# (scripts/publish-web.sh, promoted only after its preview answered) and the nightly CardTrader job
# (scripts/deploy-cardtrader-daily-checkout.sh, only when the job's own files changed and its lock is free: a job that
# is running is skipped, never waited for). A verify that fails puts the release that served before back — the Pi
# through its own installer, the overflow through scripts/nezopt-k3s.sh release — and still records the sha as failed.
#
# usage: scripts/auto-deploy-rust.sh [--dry-run | --status | --ack-migrations <sha>]
#   --dry-run          print the plan (range, changed paths, decision) and run nothing; no fetch, no state change
#   --status           last 10 state lines and whether the pause file exists
#   --ack-migrations   the owner applied the migrations of that exact sha: let the next run deploy it
# env: POKOIN_AUTODEPLOY_DIR (state, default ~/scratch/pokoin-auto-deploy), POKOIN_AUTODEPLOY_REPO (the planning
#   clone: fetch and diff only; required unless this script lives in a git checkout; never created here, a missing
#   one is exit 2 with the git clone command), POKOIN_DEPLOY_DIR (default ~/pokoin-deploy), GIT,
#   POKOIN_DEPLOY_TARGET (overflow: only the nezopt overflow, the Pi is never touched; pi+overflow (default):
#     the Pi first, then the overflow — the baseline and the verification come from the Pi),
#   BUILD_CMD (run with the sha; default the build script of the planning clone, which is moved to the tip first),
#   DEPLOY_CMD and SYNC_CMD (run in DEPLOY_CWD, default $POKOIN_DEPLOY_DIR/rust-release, i.e. the commit being
#     deployed: the Pi's installer, then the overflow sync; neither is called with POKOIN_DEPLOY_TARGET=overflow),
#   RELEASE_CMD (what POKOIN_DEPLOY_TARGET=overflow runs in their place: scripts/nezopt-k3s.sh release of DEPLOY_CWD,
#     run with the sha; it activates that commit on the overflow and never reads the Pi — docs/NEZOPT_OVERFLOW.md),
#   STATUS_CMD (scripts/nezopt-k3s.sh status of DEPLOY_CWD; prints "rust release: releases/<sha12>, Pi: <sha12>"),
#   ENV_CMD (default: the same script's read-only `env`, printing the deployment's PKN_* settings as NAME=value),
#   HEALTH_URL (https URL whose x-pokoin-release header is the Pi's release and which must answer 200; a file path
#   or file:// URL holds the sha and stands for "answers", for tests), HEALTH_WAIT_S (120), HEALTH_INTERVAL_S (5),
#   POKOIN_AUTODEPLOY_ROLLBACK (a failed verify puts the previous release back: on when HEALTH_URL is an http URL,
#     which is a real run, and off otherwise, so a test stand-in never reaches the Pi; 1 forces it on, 0 forces it
#     off whatever the URL), PI_HOST (pi-home) and PI_RUST_DIR (/srv/pokoin/rust), the release layout that
#     scripts/install-pokoin-rust.py writes,
#   WEB_CMD (default scripts/publish-web.sh of DEPLOY_CWD: upload with the sha, then --promote <version id>),
#   POKOIN_WEB_VERSIONS_LOG (the log publish-web.sh writes; its newest `promoted` row is the website baseline),
#   WEB_LIVE_URL (https://pokoin.com, checked after the promote),
#   JOB_CMD (default scripts/deploy-cardtrader-daily-checkout.sh of DEPLOY_CWD, run with the sha),
#   JOB_DIR (its checkout, default $POKOIN_DEPLOY_DIR/cardtrader-daily: the job's current commit) and
#   POKOIN_CT_DAILY_LOCK (the nightly job's own flock file, default $HOME/data/pokoin-catalog-refresh/daily.lock:
#     held means the job step is skipped, never waited for).
# exit: 0 done / skipped / paused / stalled / busy, 1 a step failed, 2 cannot plan, 3 migration-pending.
set -euo pipefail

clone_url=https://github.com/gvitolocs/pokoin.git
if [[ -n "${POKOIN_AUTODEPLOY_REPO:-}" ]]; then
  root=$POKOIN_AUTODEPLOY_REPO
elif root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel 2> /dev/null); then
  :
else
  echo "auto-deploy-rust: not inside a git checkout and POKOIN_AUTODEPLOY_REPO is not set" >&2
  echo "  set POKOIN_AUTODEPLOY_REPO to the planning clone, e.g. \$HOME/pokoin-deploy/auto-deploy-repo" >&2
  exit 2
fi
if [[ "${1:-}" != --status ]]; then
  if [[ ! -d "$root" ]]; then
    echo "auto-deploy-rust: planning repo $root does not exist. Create it with:" >&2
    echo "  git clone $clone_url $root" >&2
    exit 2
  fi
  if ! git -C "$root" rev-parse --git-dir > /dev/null 2>&1; then
    echo "auto-deploy-rust: $root is not a git repository" >&2
    exit 2
  fi
fi
# A run lasts an hour: bash reads a script as it goes, so run from a copy.
if [[ -z "${AUTODEPLOY_COPY:-}" ]]; then
  self=$(mktemp "${TMPDIR:-/tmp}/auto-deploy-rust.XXXXXX")
  cp "$0" "$self"
  AUTODEPLOY_COPY="$self" POKOIN_AUTODEPLOY_REPO="$root" exec bash "$self" "$@"
fi
trap 'rm -f "$AUTODEPLOY_COPY"' EXIT

st=${POKOIN_AUTODEPLOY_DIR:-$HOME/scratch/pokoin-auto-deploy}
deploy_dir=${POKOIN_DEPLOY_DIR:-$HOME/pokoin-deploy}
GIT=${GIT:-git}
default_build=0
if [[ -z "${BUILD_CMD:-}" ]]; then default_build=1; fi
BUILD_CMD=${BUILD_CMD:-$root/scripts/build-pokoin-rust-release.sh}
# The build puts the commit it builds into DEPLOY_CWD, so deploy, release and sync run that commit's own scripts.
DEPLOY_CWD=${DEPLOY_CWD:-$deploy_dir/rust-release}
DEPLOY_CMD=${DEPLOY_CMD:-scripts/deploy-pokoin-rust.sh}
SYNC_CMD=${SYNC_CMD:-$DEPLOY_CWD/scripts/nezopt-k3s.sh sync}
RELEASE_CMD=${RELEASE_CMD:-$DEPLOY_CWD/scripts/nezopt-k3s.sh release}
STATUS_CMD=${STATUS_CMD:-$DEPLOY_CWD/scripts/nezopt-k3s.sh status}
HEALTH_URL=${HEALTH_URL:-https://api.pokoin.com/healthz}
HEALTH_WAIT_S=${HEALTH_WAIT_S:-120}
HEALTH_INTERVAL_S=${HEALTH_INTERVAL_S:-5}
ENV_CMD=${ENV_CMD:-$DEPLOY_CWD/scripts/nezopt-k3s.sh env}
WEB_CMD=${WEB_CMD:-$DEPLOY_CWD/scripts/publish-web.sh}
WEB_VERSIONS=${POKOIN_WEB_VERSIONS_LOG:-$deploy_dir/web-versions.tsv}
WEB_LIVE_URL=${WEB_LIVE_URL:-https://pokoin.com}
JOB_CMD=${JOB_CMD:-$DEPLOY_CWD/scripts/deploy-cardtrader-daily-checkout.sh}
JOB_DIR=${JOB_DIR:-$deploy_dir/cardtrader-daily}
# The lock scripts/deploy-cardtrader-daily-checkout.sh waits on, and the nightly unit's ExecStart holds. This run never
# waits for it: held means the job step is skipped, so no auto-deploy ever blocks on a job that is still running.
JOB_LOCK=${POKOIN_CT_DAILY_LOCK:-$HOME/data/pokoin-catalog-refresh/daily.lock}
# The Pi's release layout, the one scripts/deploy-pokoin-rust.sh and scripts/install-pokoin-rust.py write:
# $PI_RUST_DIR/current links to releases/pokoin-api-<sha12>-aarch64, and the installer records the sha that link
# serves in the unit's environment file, which is what the health URL reports.
PI_HOST=${PI_HOST:-pi-home}
PI_RUST_DIR=${PI_RUST_DIR:-/srv/pokoin/rust}

# The Pi is out of service: the overflow is production on its own (docs/AUTO_DEPLOY.md). The unit says
# which of the two this run deploys; pi+overflow keeps the old behaviour of deploying the Pi first.
target=${POKOIN_DEPLOY_TARGET:-pi+overflow}
case "$target" in
  pi+overflow | overflow) ;;
  *)
    echo "auto-deploy-rust: POKOIN_DEPLOY_TARGET=$target: expected overflow (the nezopt overflow alone) or pi+overflow (the Pi, then the overflow)" >&2
    exit 2
    ;;
esac
if [[ $target == overflow ]]; then
  serving_source=$STATUS_CMD
else
  serving_source=$HEALTH_URL
fi
# the step a settings, website or job check named, for the caller's state line
step_failed=""

mode=run ack=""
case "${1:-}" in
  "") ;;
  --dry-run) mode=dry ;;
  --status) mode=status ;;
  --ack-migrations) mode=ack; ack=${2:?--ack-migrations needs a sha} ;;
  *) echo "usage: $0 [--dry-run | --status | --ack-migrations <sha>]" >&2; exit 2 ;;
esac

mkdir -p "$st/log"
logf=$st/log/results.log
log() { echo "$(date -u +%FT%TZ) auto-deploy-rust: $*"; }
g() { "$GIT" -C "$root" "$@"; }
indent() { local l; while IFS= read -r l; do printf '    %s\n' "$l"; done <<< "$1"; }
state_of() { # sha -> last state word, empty when unknown
  [[ -f "$st/state" ]] || return 0
  awk -v s="$1" '$1 == s { v = $2 } END { if (v) print v }' "$st/state"
}
record() { printf '%s %s%s\n' "$1" "$2" "${3:+ $3}" >> "$st/state"; }
last_done() { # newest sha recorded done that this repo still knows
  [[ -f "$st/state" ]] || return 0
  local s
  while read -r s; do
    if g cat-file -e "$s^{commit}" 2> /dev/null; then echo "$s"; return 0; fi
  done < <(awk '$2 == "done" { print $1 }' "$st/state" | tac)
}
pi_release() { # the sha the Pi serves, empty when unknown
  local v=""
  case "$HEALTH_URL" in
    file://*) v=$(head -n1 "${HEALTH_URL#file://}" 2> /dev/null || true) ;;
    http*) v=$(curl -fsSI --max-time 10 --retry 2 "$HEALTH_URL" 2> /dev/null | tr -d '\r' | awk 'tolower($1) == "x-pokoin-release:" { print $2 }' || true) ;;
    *) v=$(head -n1 "$HEALTH_URL" 2> /dev/null || true) ;;
  esac
  if [[ "$v" =~ ^[0-9a-f]{40}$ ]]; then echo "$v"; fi
  return 0
}
run_cmd() { # cwd command args... : the command's output (stdout and stderr) on stdout, its status as the return
  local cwd=$1 cmd=$2
  shift 2
  (cd "$cwd" && bash -c "$cmd \"\$@\"" _ "$@")
}
overflow_release() { # the sha the overflow runs, from its own status line, empty when unknown
  local out s
  out=$(run_cmd "$DEPLOY_CWD" "$STATUS_CMD" 2> /dev/null) || return 0
  s=$(sed -n 's/^rust release: releases\/\([0-9a-f]\{12\}\).*/\1/p' <<< "$out" | head -n1)
  [[ -n "$s" ]] || return 0
  # the sha12 of the release name, resolved to a full sha this repo knows
  g rev-parse --verify --quiet "$s^{commit}" 2> /dev/null || true
  return 0
}
serving_release() { # the sha what this run's target serves, empty when unreadable
  if [[ "$target" == overflow ]]; then overflow_release; else pi_release; fi
}
health_answers() { # HEALTH_URL answers 200 (a file path or file:// URL stands for it: that it is readable)
  case "$HEALTH_URL" in
    file://*) [[ -r "${HEALTH_URL#file://}" ]] ;;
    http*)
      local code
      code=$(curl -sS -o /dev/null -w '%{http_code}' --max-time 10 --retry 2 "$HEALTH_URL" 2> /dev/null || true)
      [[ "$code" == 200 ]]
      ;;
    *) [[ -r "$HEALTH_URL" ]] ;;
  esac
}
http_code() { # url: its status code, empty when it could not be asked
  curl -sS -o /dev/null -w '%{http_code}' --max-time 20 "$1" 2> /dev/null || true
}
html_ok() { # url: it answers 200 and its content type starts with text/html
  local out
  out=$(curl -sS -o /dev/null -w '%{http_code} %{content_type}' --max-time 20 "$1" 2> /dev/null || true)
  [[ "${out%% *}" == 200 && "${out#* }" == text/html* ]]
}

if [[ $mode == status ]]; then
  if [[ -f "$st/state" ]]; then tail -n 10 "$st/state"; else echo "(no state yet)"; fi
  if [[ -e "$st/pause" ]]; then echo "PAUSED: $st/pause exists"; else echo "not paused"; fi
  exit 0
fi
if [[ -e "$st/pause" ]]; then
  log "paused ($st/pause exists): $(head -c 300 "$st/pause" | tr '\n' ' ')"
  exit 0
fi
if [[ $mode == ack ]]; then
  full=$(g rev-parse --verify "$ack^{commit}") || { log "unknown commit $ack"; exit 2; }
  echo "$full" >> "$st/acked"
  # a failed sha is final; stalled lets the next trigger deploy this one
  record "$full" stalled "ack-migrations by $(id -un)"
  log "migrations of $full acknowledged: the next run may deploy exactly this sha"
  exit 0
fi

if [[ $mode == run ]]; then
  exec 9> "$st/lock"
  flock -n 9 || { log "another run is going"; exit 0; }
fi

fetch() { g fetch -q origin; }
tip_of() { g rev-parse --verify "refs/remotes/origin/main^{commit}"; }

# plan <tip>: sets decision (deploy|skip|migration|nobase), reason, base, changed (paths), sqlfiles
plan() {
  local tip=$1 remote done_sha
  decision=skip reason="" base="" changed="" sqlfiles=""
  case "$(state_of "$tip")" in
    done | failed) reason="tip already $(state_of "$tip")"; return 0 ;;
  esac
  done_sha=$(last_done)
  remote=$(serving_release)
  if [[ -n "$remote" ]] && ! g cat-file -e "$remote^{commit}" 2> /dev/null; then remote=""; fi
  # the newer of: last sha this automation deployed, what the target runs (a hand deploy moves it on)
  if [[ -n "$done_sha" && -n "$remote" ]]; then
    if g merge-base --is-ancestor "$done_sha" "$remote"; then base=$remote; else base=$done_sha; fi
  else
    base=${done_sha:-$remote}
  fi
  if [[ -z "$base" ]]; then
    decision=nobase reason="no last done sha and the release of the $target target is unreadable ($serving_source)"
    return 0
  fi
  if [[ "$base" == "$tip" ]]; then reason="tip is already deployed"; return 0; fi
  changed=$(g diff --name-only "$base" "$tip" -- pokoin-rust deploy/systemd/pokoin-rust-api.service)
  sqlfiles=$(g diff --name-only "$base" "$tip" -- scripts/sql)
  if [[ -z "$changed" ]]; then
    reason="nothing under pokoin-rust/ or the api unit changed since ${base:0:12}"
    return 0
  fi
  if [[ -n "$sqlfiles" ]] && ! grep -qx "$tip" "$st/acked" 2> /dev/null; then
    decision=migration reason="migration-pending"
    return 0
  fi
  decision=deploy reason="pokoin-rust changed since ${base:0:12}${sqlfiles:+ (migrations acknowledged)}"
}

step() { # name cwd command args... : output to the sha log; returns the command's status
  local name=$1 cwd=$2 cmd=$3
  shift 3
  log "step $name" | tee -a "$logf"
  (cd "$cwd" && bash -c "$cmd \"\$@\"" _ "$@") >> "$logf" 2>&1
}

verify() { # sha: the Pi serves it, and the overflow shows the same release
  local sha=$1 end got out
  end=$((SECONDS + HEALTH_WAIT_S))
  while :; do
    got=$(pi_release)
    [[ "$got" == "$sha" ]] && break
    if ((SECONDS >= end)); then
      log "verify: x-pokoin-release is '${got:-none}', wanted $sha" | tee -a "$logf"
      return 1
    fi
    sleep "$HEALTH_INTERVAL_S"
  done
  out=$(cd "$DEPLOY_CWD" && bash -c "$STATUS_CMD" 2>&1) || true
  printf '%s\n' "$out" >> "$logf"
  if ! grep -E '^rust release:' <<< "$out" | grep -q "releases/${sha:0:12}"; then
    log "verify: overflow release is not ${sha:0:12}" | tee -a "$logf"
    return 1
  fi
  return 0
}

verify_overflow() { # sha: the overflow runs it (status line) and the health URL answers 200
  local sha=$1 end got=""
  end=$((SECONDS + HEALTH_WAIT_S))
  while :; do
    got=$(overflow_release)
    [[ "$got" == "$sha" ]] && break
    if ((SECONDS >= end)); then
      log "verify: $STATUS_CMD shows release '${got:-none}', wanted $sha" | tee -a "$logf"
      return 1
    fi
    sleep "$HEALTH_INTERVAL_S"
  done
  end=$((SECONDS + HEALTH_WAIT_S))
  while :; do
    health_answers && break
    if ((SECONDS >= end)); then
      log "verify: $HEALTH_URL did not answer 200" | tee -a "$logf"
      return 1
    fi
    sleep "$HEALTH_INTERVAL_S"
  done
  log "verify: the overflow runs ${sha:0:12} and $HEALTH_URL answers" | tee -a "$logf"
  return 0
}

verify_step() { # sha: the API step's own check, by the target
  local sha=$1
  if [[ "$target" == overflow ]]; then
    verify_overflow "$sha" || return 1
  else
    verify "$sha" || return 1
  fi
  report "$sha done api"
  return 0
}

# A failed verify means the release this run switched to is not serving, so both targets go back to what served
# before it — through the same installers the forward path uses, which digest-check the artifact, move the link
# atomically, restart the service and re-readiness-check it, and put themselves back when any of that fails.
rollback_armed() { # a rollback reaches the live Pi, and HEALTH_URL is the real https URL in a run while the test
  # suite's stand-in for it is a file: nothing is asked of the Pi or the overflow unless the URL says http
  case "${POKOIN_AUTODEPLOY_ROLLBACK:-}" in
    0) return 1 ;;
    1) return 0 ;;
    *) [[ "$HEALTH_URL" == http* ]] ;;
  esac
}
pi_snapshot() { # the sha the Pi serves now, empty when it cannot be asked
  local out
  out=$(ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" "'$PI_RUST_DIR/current' --version" 2> /dev/null) || return 0
  sed -n 's/.*"commit":"\([0-9a-f]\{40\}\)".*/\1/p' <<< "$out" | head -n1
  return 0
}
pi_rollback() { # sha: the release that served before is serving again, 0 when it is
  local sha=$1 prev_release dir served digest status
  prev_release="$PI_RUST_DIR/releases/pokoin-api-${sha:0:12}-aarch64"
  dir="/tmp/pokoin-rust-rollback-$sha"
  served=$(ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" "'$prev_release' --version" 2> /dev/null || true)
  if ! grep -q "\"commit\":\"$sha\"" <<< "$served"; then
    log "rollback: $prev_release is not a $sha build, so the Pi keeps serving what it serves" | tee -a "$logf"
    return 1
  fi
  digest=$(ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" "sha256sum '$prev_release'" 2> /dev/null | cut -d ' ' -f 1 || true)
  if [[ ! "$digest" =~ ^[0-9a-f]{64}$ ]]; then
    log "rollback: the digest of $prev_release could not be read, so the Pi keeps serving what it serves" | tee -a "$logf"
    return 1
  fi
  ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" "mkdir -p '$dir'" 2> /dev/null || return 1
  scp -q "$DEPLOY_CWD/scripts/install-pokoin-rust.py" "$PI_HOST:$dir/install.py" || return 1
  scp -q "$DEPLOY_CWD/deploy/systemd/pokoin-rust-api.service" "$PI_HOST:$dir/api.service" || return 1
  log "rollback: the Pi goes back to ${sha:0:12} through scripts/install-pokoin-rust.py" | tee -a "$logf"
  if ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" \
    "python3 '$dir/install.py' --candidate '$prev_release' --commit '$sha' --sha256 '$digest' --unit '$dir/api.service'" \
    >> "$logf" 2>&1; then
    status=0
    log "rollback: the Pi is serving ${sha:0:12} again and answered ready" | tee -a "$logf"
  else
    status=1
    log "ROLLBACK FAILED: the Pi is not back on ${sha:0:12}; the installer's own output is in $logf" | tee -a "$logf"
  fi
  ssh -o BatchMode=yes -o ConnectTimeout=10 "$PI_HOST" "rm -rf '$dir'" > /dev/null 2>&1 || true
  return "$status"
}
rollback_release() { # tip prev_pi prev_ov: every target this run switched goes back to what served before it
  local tip=$1 prev_pi=$2 prev_ov=$3
  if [[ "$target" != overflow ]]; then
    if [[ -n "$prev_pi" ]]; then
      pi_rollback "$prev_pi" || true
    else
      log "rollback: the Pi's release before this run could not be read, so the Pi is left as it is" | tee -a "$logf"
    fi
  fi
  if [[ -n "$prev_ov" ]]; then
    log "rollback: the overflow goes back to ${prev_ov:0:12}" | tee -a "$logf"
    if step release "$DEPLOY_CWD" "$RELEASE_CMD" "$prev_ov"; then
      log "rollback: the overflow is serving ${prev_ov:0:12} again" | tee -a "$logf"
    else
      log "ROLLBACK FAILED: the overflow is still on $tip; run $RELEASE_CMD $prev_ov by hand" | tee -a "$logf"
    fi
  else
    log "rollback: the overflow's release before this run could not be read, so it is left as it is" | tee -a "$logf"
  fi
  return 0
}

env_snapshot() { # the deployment's PKN_* settings, one NAME=value line each, sorted; empty when unreadable
  local out
  out=$(run_cmd "$DEPLOY_CWD" "$ENV_CMD" 2>&1) || true
  # || true: an ENV_CMD that prints no PKN_ line at all is a normal reading of the script's own defaults
  printf '%s\n' "$out" | grep -E '^PKN_[A-Za-z0-9_]+=' | sort || true
}

settings_step() { # tip: a deploy must never move the API's settings; $settings_before was read before the API step
  local tip=$1 after
  after=$(env_snapshot)
  if [[ -z "$settings_before" && -z "$after" ]]; then
    log "settings: $ENV_CMD printed no PKN_ line, so there was nothing to compare" | tee -a "$logf"
    report "$tip skipped settings"
    return 0
  fi
  printf 'settings before: %s\nsettings after: %s\n' "${settings_before:-none}" "${after:-none}" >> "$logf"
  if [[ "$after" == "$settings_before" ]]; then
    log "settings: the deployment's PKN_ values are unchanged" | tee -a "$logf"
    report "$tip done settings"
    return 0
  fi
  step_failed=settings
  log "settings: the deployment's PKN_ values CHANGED — stopping here, the website and the job get nothing:" | tee -a "$logf"
  indent "$after" | tee -a "$logf"
  return 1
}

# What the website build reads: scripts/publish-web.sh takes the whole commit but runs scripts/build-web.sh,
# which copies index.html, home/, robots.txt, llms.txt, site.webmanifest, bimi.svg, audit/, explorer/,
# download/, the root sitemaps and google-shopping files, and builds market/ plus solid/ (whose vite config
# imports content/ and scripts/build-product-pages.mjs), then uploads with wrangler.pokoin-web.jsonc, whose
# main is workers/. A path outside this list cannot reach the site, so it starts no publish. The two patterns are
# the SEO files scripts/refresh-site-map.sh generates and commits: named by pattern, because their number changes.
WEB_INPUTS=(
  index.html robots.txt llms.txt site.webmanifest bimi.svg
  sitemap.xml sitemap-hubs.xml sitemap-pokemon.xml sitemap-sets.xml
  sitemap-cards-*.xml google-shopping.txt google-shopping-*.xml
  home market solid content workers audit explorer download wrangler.pokoin-web.jsonc
  scripts/build-web.sh scripts/build-product-pages.mjs scripts/build-catalog-discovery.mjs
  scripts/build-seo-sitemaps.mjs scripts/carry-web-release-chunks.mjs
  scripts/write-cloudflare-web-routing.mjs scripts/two-step-web-release.mjs
  scripts/publish-web.sh scripts/lib)

web_baseline() { # the newest sha publish-web.sh promoted, empty when there is none this repo knows
  [[ -f "$WEB_VERSIONS" ]] || return 0
  local s
  while read -r s; do
    if [[ -n "$s" ]] && g cat-file -e "$s^{commit}" 2> /dev/null; then echo "$s"; return 0; fi
  done < <(awk -F'\t' '$4 == "promoted" && $3 ~ /^[0-9a-f]{40}$/ { print $3 }' "$WEB_VERSIONS" | tac)
  return 0
}

web_step() { # tip: publish the website when its own inputs changed; never promote after a failed preview
  local tip=$1 base changed out id preview path code
  base=$(web_baseline)
  if [[ -z "$base" ]]; then
    log "web: no promoted sha readable in $WEB_VERSIONS, so there is no website baseline: the website step is skipped" | tee -a "$logf"
    report "$tip skipped web"
    return 0
  fi
  if [[ "$base" == "$tip" ]]; then
    log "web: the live website already runs ${tip:0:12}" | tee -a "$logf"
    report "$tip skipped web"
    return 0
  fi
  changed=$(g diff --name-only --no-renames "$base" "$tip" -- "${WEB_INPUTS[@]}" 2> /dev/null) || changed=""
  if [[ -z "$changed" ]]; then
    log "web: nothing the website build reads changed since ${base:0:12}" | tee -a "$logf"
    report "$tip skipped web"
    return 0
  fi
  log "web: website inputs changed since ${base:0:12}; uploading $tip" | tee -a "$logf"
  indent "$changed" >> "$logf"
  if ! out=$(run_cmd "$DEPLOY_CWD" "$WEB_CMD" "$tip" 2>&1); then
    printf '%s\n' "$out" >> "$logf"
    step_failed=web-upload
    log "web: $WEB_CMD $tip failed; nothing was promoted" | tee -a "$logf"
    return 1
  fi
  printf '%s\n' "$out" >> "$logf"
  id=$(grep -oE 'Version ID: [0-9a-f-]{36}' <<< "$out" | head -1 | awk '{print $3}') || id=""
  preview=$(grep -oE 'https://[^[:space:]]+workers\.dev' <<< "$out" | head -1) || preview=""
  if [[ -z "$id" || -z "$preview" ]]; then
    step_failed=web-upload
    log "web: the upload printed no version id or Version Preview URL (id '${id:-none}', preview '${preview:-none}'); nothing was promoted" | tee -a "$logf"
    return 1
  fi
  preview=${preview%/}
  for path in / /marketplace; do
    if ! html_ok "$preview$path"; then
      step_failed=web-preview
      log "web: the preview $preview$path did not answer 200 with text/html; version $id keeps no traffic" | tee -a "$logf"
      return 1
    fi
  done
  log "web: the preview answered for / and /marketplace; promoting $id" | tee -a "$logf"
  if ! out=$(run_cmd "$DEPLOY_CWD" "$WEB_CMD" --promote "$id" 2>&1); then
    printf '%s\n' "$out" >> "$logf"
    step_failed=web-promote
    log "web: $WEB_CMD --promote $id failed" | tee -a "$logf"
    return 1
  fi
  printf '%s\n' "$out" >> "$logf"
  code=$(http_code "$WEB_LIVE_URL/")
  if [[ "$code" != 200 ]]; then
    step_failed=web-verify
    log "web: promoted $id but $WEB_LIVE_URL/ answered '${code:-nothing}', wanted 200" | tee -a "$logf"
    return 1
  fi
  log "web: $WEB_LIVE_URL/ answers 200; the website runs ${tip:0:12} (version $id)" | tee -a "$logf"
  report "$tip done web"
  return 0
}

# The files the nightly job runs: scripts/run-all-cardtrader-daily.sh and, following the references they
# make to each other, every scripts/ file it sources or calls. A name this repo does not hold (a tool of
# another checkout) is left out.
job_files() { # tip: one path per line
  local tip=$1 f ref
  local -a queue=(scripts/run-all-cardtrader-daily.sh)
  local -a seen=()
  while ((${#queue[@]} > 0)); do
    f=${queue[0]}
    queue=("${queue[@]:1}")
    [[ " ${seen[*]-} " == *" $f "* ]] && continue
    seen+=("$f")
    printf '%s\n' "$f"
    while IFS= read -r ref; do
      [[ -n "$ref" ]] || continue
      g cat-file -e "$tip:$ref" 2> /dev/null || continue
      queue+=("$ref")
    done < <(g show "$tip:$f" 2> /dev/null | grep -oE 'scripts/[A-Za-z0-9._-]+' | sort -u || true)
  done
  return 0
}

job_busy() { # 0 when the nightly job holds its lock. A subshell takes and drops it, so this only asks; it never waits.
  # A lock file that cannot be opened at all counts as held: a job this run cannot prove is idle is left alone.
  ! (exec 8<>"$JOB_LOCK" && flock -n 8) 2> /dev/null
}

job_step() { # tip: move the nightly job's checkout when the job's own files changed
  local tip=$1 head changed
  local -a files=()
  head=$("$GIT" -C "$JOB_DIR" rev-parse HEAD 2> /dev/null) || head=""
  if [[ -z "$head" ]] || ! g cat-file -e "$head^{commit}" 2> /dev/null; then
    log "job: $JOB_DIR holds no commit this repo knows (${head:-none}), so the job's baseline is unknown: the step is skipped" | tee -a "$logf"
    report "$tip skipped job"
    return 0
  fi
  if [[ "$head" == "$tip" ]]; then
    log "job: the nightly job already runs ${tip:0:12}" | tee -a "$logf"
    report "$tip skipped job"
    return 0
  fi
  mapfile -t files <<< "$(job_files "$tip")"
  changed=$(g diff --name-only --no-renames "$head" "$tip" -- "${files[@]}" 2> /dev/null) || changed=""
  if [[ -z "$changed" ]]; then
    log "job: no nightly-job file changed since ${head:0:12}" | tee -a "$logf"
    report "$tip skipped job"
    return 0
  fi
  log "job: the job's own files changed since ${head:0:12}:" | tee -a "$logf"
  indent "$changed" >> "$logf"
  if job_busy; then
    log "job: nightly job running ($JOB_LOCK is held, or unopenable): the step is skipped, this run never waits for it" | tee -a "$logf"
    report "$tip skipped job"
    return 0
  fi
  if ! step job "$DEPLOY_CWD" "$JOB_CMD" "$tip"; then
    step_failed=job
    log "job: $JOB_CMD $tip failed" | tee -a "$logf"
    return 1
  fi
  log "job: the nightly job runs ${tip:0:12}" | tee -a "$logf"
  report "$tip done job"
  return 0
}

tail_steps() { # tip: the website step, then the nightly-job step
  local tip=$1
  web_step "$tip" || return 1
  job_step "$tip" || return 1
  return 0
}

run_sha() { # tip: the steps in order; records the final state
  local tip=$1 failed_step="" settings_before="" prev_pi="" prev_ov=""
  step_failed=""
  record "$tip" started
  logf=$st/log/$tip.log
  : > "$logf"
  log "deploying $tip (target: $target)" | tee -a "$logf"
  # the deployment's settings, read before anything of this run can change them
  settings_before=$(env_snapshot)
  # the releases this run is about to switch away from, read while they still serve, so a failed verify has
  # somewhere to go back to. Nothing is asked of the Pi or the overflow when the rollback is not armed, and an
  # overflow-only run never asks the Pi, because that run does not touch it.
  if rollback_armed; then
    if [[ "$target" != overflow ]]; then
      prev_pi=$(pi_snapshot)
    fi
    prev_ov=$(overflow_release)
  fi
  # With POKOIN_DEPLOY_TARGET=overflow this run touches neither the Pi nor SYNC_CMD: `nezopt-k3s.sh sync` follows the Pi's
  # release and rebuilds the env secret from the Pi's settings file, and its unit is blocked on purpose. The overflow
  # target activates the commit itself with scripts/nezopt-k3s.sh release <sha> (docs/NEZOPT_OVERFLOW.md).
  # the default build script is the planning clone's: move it to the tip so the tip's own build script runs
  if [[ $default_build == 1 ]] && ! g checkout -q --detach "$tip" >> "$logf" 2>&1; then
    failed_step=build
  elif ! step build "$root" "$BUILD_CMD" "$tip"; then
    if grep -q "Not starting the build" "$logf"; then
      record "$tip" stalled "build refused: low disk"
      log "stalled: the build refused to start (disk); the next trigger retries" | tee -a "$logf"
      return 0
    fi
    failed_step=build
  elif [[ $target == overflow ]] && ! step release "$DEPLOY_CWD" "$RELEASE_CMD" "$tip"; then failed_step=release
  elif [[ $target != overflow ]] && ! step deploy "$DEPLOY_CWD" "$DEPLOY_CMD"; then failed_step=deploy
  elif [[ $target != overflow ]] && ! step sync "$DEPLOY_CWD" "$SYNC_CMD"; then failed_step=sync
  elif ! verify_step "$tip"; then failed_step=verify
  elif ! settings_step "$tip"; then failed_step=$step_failed
  elif ! tail_steps "$tip"; then failed_step=$step_failed
  fi
  if [[ -n "$failed_step" ]]; then
    if [[ "$failed_step" == verify ]] && rollback_armed; then
      log "rolling back the release this run switched to" | tee -a "$logf"
      rollback_release "$tip" "$prev_pi" "$prev_ov"
    fi
    record "$tip" failed "$failed_step"
    report "$tip failed $failed_step"
    log "FAILED at $failed_step for $tip (log: $logf). Not retried; see docs/AUTO_DEPLOY.md" | tee -a "$logf"
    return 1
  fi
  record "$tip" "done"
  if [[ "$target" == overflow ]]; then
    log "done: $tip is live on the overflow, the website and the nightly job" | tee -a "$logf"
  else
    log "done: $tip is live on the Pi and the overflow, the website and the nightly job" | tee -a "$logf"
  fi
  return 0
}

# One summary line per final state. The owner hears about a failure because the script then exits non-zero, which
# fails the unit and fires the user-wide OnFailure= drop-in (pokoin-notify@, mail + push). A success is only logged.
report() { echo "$(date -u +%FT%TZ) $*" >> "$st/log/results.log"; }

if [[ $mode == dry ]]; then
  tip=$(tip_of) || { log "no origin/main in $root"; exit 2; }
  plan "$tip"
  echo "dry run (no fetch: origin/main as this checkout last saw it)"
  echo "  tip:      $tip"
  echo "  target:   $target"
  echo "  base:     ${base:-unknown}"
  echo "  decision: $decision"
  echo "  reason:   $reason"
  if [[ -n "$changed" ]]; then echo "  changed:"; indent "$changed"; fi
  if [[ -n "$sqlfiles" ]]; then echo "  scripts/sql:"; indent "$sqlfiles"; fi
  if [[ $decision == deploy ]]; then
    if [[ $target == overflow ]]; then
      echo "  api:      $BUILD_CMD $tip; $RELEASE_CMD $tip (no Pi and no sync: POKOIN_DEPLOY_TARGET=overflow); verify $STATUS_CMD and $HEALTH_URL"
    else
      echo "  api:      $BUILD_CMD $tip; (cd $DEPLOY_CWD && $DEPLOY_CMD); $SYNC_CMD; verify $HEALTH_URL and the overflow release"
    fi
    echo "  settings: $ENV_CMD before the API step and after it; a difference is failed settings and stops here"
    echo "  website:  $WEB_CMD $tip, its preview checked for / and /marketplace, then $WEB_CMD --promote <id>; baseline: the newest promoted sha in $WEB_VERSIONS"
    echo "  job:      $JOB_CMD $tip when the nightly job's own files changed since $JOB_DIR and $JOB_LOCK is free"
  fi
  if [[ $decision == skip ]]; then
    echo "  website and job are still looked at: their baselines are $WEB_VERSIONS and $JOB_DIR"
  fi
  exit 0
fi

rc=0
for round in 1 2; do
  fetch || { log "git fetch origin failed"; exit 2; }
  tip=$(tip_of) || { log "no origin/main in $root"; exit 2; }
  plan "$tip"
  case $decision in
    skip)
      log "skip $tip: $reason"
      case "$(state_of "$tip")" in
        done | failed | skipped) ;;
        *)
          # the API needs nothing, but the website and the nightly job have baselines of their own
          record "$tip" skipped "$reason"
          report "$tip skipped api"
          report "$tip skipped settings"
          logf=$st/log/$tip.log
          step_failed=""
          if ! tail_steps "$tip"; then
            record "$tip" failed "$step_failed"
            report "$tip failed $step_failed"
            log "FAILED at $step_failed for $tip (log: $logf). Not retried; see docs/AUTO_DEPLOY.md" | tee -a "$logf"
            rc=1
          fi
          ;;
      esac
      ;;
    nobase)
      record "$tip" failed "no-baseline"
      log "FAILED: $reason"
      report "$tip failed no-baseline"
      exit 2
      ;;
    migration)
      record "$tip" failed migration-pending
      {
        log "migration-pending for $tip: scripts/sql changed since ${base:0:12}; not deploying. Files:"
        indent "$sqlfiles"
        log "apply them on the writer, then deploy by hand, or: scripts/auto-deploy-rust.sh --ack-migrations $tip"
      } | tee "$st/log/$tip.log"
      report "$tip failed migration-pending"
      rc=3
      ;;
    deploy)
      if run_sha "$tip"; then
        if [[ "$(state_of "$tip")" == "done" ]]; then report "$tip done"; fi
      else
        report "$tip failed (log: $st/log/$tip.log)"
        rc=1
      fi
      ;;
  esac
  # a commit that landed during the run gets one more round
  if [[ $round == 2 || $rc != 0 ]]; then break; fi
  fetch || break
  if [[ "$(tip_of)" == "$tip" ]]; then break; fi
done
exit "$rc"
