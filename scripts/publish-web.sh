#!/usr/bin/env bash
# Publish pokoin.com (Cloudflare Workers Static Assets `pokoin-web`) from an
# exact origin/main commit. docs/WEB_HOST.md#deploying explains each step.
#
# The build runs from `git archive <sha>`, never the working tree. The upload
# carries the /market/s/* chunks of every release less than 24 hours past being the
# newest, and never fewer than the last two (scripts/carry-web-release-chunks.mjs), so
# tabs and edges still on the old shell keep finding their chunks. Nothing gets traffic
# until --promote.
#
# One build is uploaded as two versions (scripts/two-step-web-release.mjs), because a
# promote moves every visitor to the new version at once and for about a minute some
# edges still serve the old one: the final version is what is uploaded today, and the
# files version holds the same files with the shells that are live now under them, so it
# can take traffic without naming a file nobody has yet. --promote of such a build goes
# files version -> wait -> final version; a build that adds no file, and every older
# version, still promotes in one step.
#
# Usage (nezopt):
#   scripts/publish-web.sh [<sha>]                  # build + upload both versions (no traffic)
#   scripts/publish-web.sh --build-only [<sha>]     # build any commit into a temp dir, print it, stop
#   scripts/publish-web.sh --promote <version-id>   # deploy an uploaded version at 100%
#
# --promote prints how many of Cloudflare's retained versions this host uploaded through the CI gate. An id it
# did not record is still promoted (the rollback path), until every retained version went through the gate: then
# such an id is refused, because it cannot be an older-than-the-gate rollback target any more.
# --promote also re-runs the live Rust API skew check (scripts/lib/require-api-synced.sh) for the promoted commit, or
# for origin/main when the id carries no recorded commit; a promote is never allowed past undeployed pokoin-rust/.
#
# WRANGLER=<path> picks the wrangler binary (default: wrangler on PATH, else npx wrangler@4).
# The live site both versions are read from and waited on is https://pokoin.com:
#   POKOIN_WEB_ORIGIN        another origin, or file://<dir> as a stand-in of the live site
#   POKOIN_WEB_WAIT_MIN_S    how long after the files promote the wait may end (default 60)
#   POKOIN_WEB_WAIT_ROUNDS   rounds in a row that must all answer 200 (default 3)
#   POKOIN_WEB_TIMEOUT_S     stop the promote after this long waiting (default 300)
#   POKOIN_WEB_CONCURRENCY   file requests of one round in flight (default 16)
#   POKOIN_WEB_ALLOW_NEW_SHELL=1  let the files version serve a shell the live site lacks
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
# shellcheck source=/dev/null
. "$(dirname "${BASH_SOURCE[0]}")/lib/load-cf-env.sh"

if [ -n "${WRANGLER:-}" ]; then
  WRANGLER_CMD=("$WRANGLER")
elif command -v wrangler >/dev/null 2>&1; then
  WRANGLER_CMD=(wrangler)
else
  WRANGLER_CMD=(npx --yes wrangler@4)
fi

# Every version this script uploads or promotes: <UTC>\t<version-id>\t<sha>\t<kind>, where kind is
# green|override for the final version, files-green|files-override for its files version, files-none
# for a build that needs none (its id column is "-"), and promoted|promoted-files|promoted-unrecorded
# for a deploy that happened.
VERSIONS_LOG="${POKOIN_WEB_VERSIONS_LOG:-$HOME/pokoin-deploy/web-versions.tsv}"
record_version() { # version-id sha kind: a log problem warns, it never stops a publish
  { mkdir -p "$(dirname "$VERSIONS_LOG")" \
    && printf '%s\t%s\t%s\t%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" "$2" "$3" >> "$VERSIONS_LOG"; } 2> /dev/null \
    || echo "publish-web: WARNING cannot write $VERSIONS_LOG" >&2
}

# The site both versions are read from and waited on. file://<dir> stands in for it offline, the
# same seam as POKOIN_API_HEALTH_URL of scripts/lib/require-api-synced.sh.
WEB_ORIGIN="${POKOIN_WEB_ORIGIN:-https://pokoin.com}"
TWO_STEP="$ROOT/scripts/two-step-web-release.mjs"
WAIT_MIN_S="${POKOIN_WEB_WAIT_MIN_S:-60}"
WAIT_ROUNDS="${POKOIN_WEB_WAIT_ROUNDS:-3}"
WAIT_TIMEOUT_S="${POKOIN_WEB_TIMEOUT_S:-300}"
WAIT_CONCURRENCY="${POKOIN_WEB_CONCURRENCY:-16}"

version_id_of() { # wrangler's upload output -> the version id it printed first
  printf '%s' "$1" | grep -oE 'Version ID: [0-9a-f-]{36}' | head -1 | awk '{print $3}'
}

mode=upload
case "${1:-}" in
  --promote)
    VERSION_ID="${2:?--promote requires a version id}"
    # Promoting an older version is the rollback path, so an id this host did not upload is not refused outright:
    # it gets a warning and a `promoted-unrecorded` line. The exception exists for versions uploaded before the CI
    # gate, so it ends by itself once every retained version went through the gate (docs/CI.md, "Deploy gate").
    PROMOTE_SHA="$(awk -F'\t' -v id="$VERSION_ID" '$2 == id && $3 != "-" { print $3; exit }' "$VERSIONS_LOG" 2> /dev/null || true)"

    # The retained versions, as wrangler lists them. The `--json` shape (an array of objects with an `id`) is taken
    # from the Cloudflare documentation and has not been seen from the real tool by this run: the count line below
    # makes a wrong assumption visible at the first real promote.
    list_why=
    retained_ids=
    if ! list_json="$("${WRANGLER_CMD[@]}" versions list --name pokoin-web --json 2> /dev/null)"; then
      list_why="wrangler versions list did not answer"
    elif ! retained_ids="$(printf '%s\n' "$list_json" | jq -r '.[].id' 2> /dev/null)"; then
      list_why="wrangler versions list did not answer with JSON"
    fi
    retained=0
    gated=0
    if [ -z "$list_why" ]; then
      while IFS= read -r id; do
        case "$id" in "" | null) continue ;; esac
        retained=$((retained + 1))
        # Both versions of a build were uploaded through the gate, so both kinds count here: the
        # exception below has to end once every retained version did.
        if awk -F'\t' -v id="$id" '$2 == id && $4 ~ /^(files-)?(green|override)$/ { found = 1; exit } END { exit !found }' \
          "$VERSIONS_LOG" 2> /dev/null; then
          gated=$((gated + 1))
        fi
      done <<< "$retained_ids"
      [ "$retained" -gt 0 ] || list_why="no version id came back"
    fi
    all_through_gate=0
    if [ -n "$list_why" ]; then
      echo "publish-web: the retained versions could not be listed ($list_why)"
    else
      echo "publish-web: $gated of $retained retained versions were uploaded through the gate"
      if [ "$gated" = "$retained" ]; then all_through_gate=1; fi
    fi

    # The same self-check the upload path gets through the gate, but a warning while an old checkout can still be
    # a rollback target, and a refusal only once every retained version was gated.
    if ! git fetch -q origin main 2> /dev/null; then
      echo "publish-web: WARNING git fetch origin main failed; this checkout's deploy scripts were not compared with origin/main" >&2
    elif ! self_note="$(bash "$ROOT/scripts/require-ci-green.sh" --self-check-only --repo-dir "$ROOT" \
      --caller-script "$ROOT/scripts/publish-web.sh" \
      --caller-script "$ROOT/scripts/lib/require-api-synced.sh" 2>&1)"; then
      if [ "$all_through_gate" = 1 ]; then
        printf '%s\n' "$self_note" >&2
        exit 1
      fi
      echo "publish-web: WARNING promoting anyway: this checkout's deploy scripts are not origin/main's, and an old checkout is still a possible rollback target" >&2
      printf '%s\n' "$self_note" >&2
    fi

    if [ -n "$PROMOTE_SHA" ]; then
      PROMOTE_KIND=promoted
    elif [ "$all_through_gate" = 1 ]; then
      echo "publish-web: REFUSED version $VERSION_ID was not uploaded through this script; every retained version was, so this one is not a rollback target." >&2
      exit 1
    else
      echo "publish-web: WARNING version $VERSION_ID was not uploaded through this script on this host; its commit's CI state is unknown" >&2
      PROMOTE_SHA=-
      PROMOTE_KIND=promoted-unrecorded
    fi
    # The two versions one build was uploaded as share the commit column, so a promote finds its
    # pair there. An id recorded as a files version is never promoted on its own: it serves the old
    # shells on purpose, so promoting it alone would leave the build's pages never taking traffic.
    FILES_ID=
    if [ -n "$PROMOTE_SHA" ] && [ "$PROMOTE_SHA" != "-" ]; then
      if awk -F'\t' -v id="$VERSION_ID" '$2 == id && $4 ~ /^files-(green|override)$/ { found = 1; exit } END { exit !found }' \
        "$VERSIONS_LOG" 2> /dev/null; then
        FINAL_ID="$(awk -F'\t' -v sha="$PROMOTE_SHA" '$3 == sha && ($4 == "green" || $4 == "override") { print $2 }' \
          "$VERSIONS_LOG" 2> /dev/null | tail -1)"
        echo "publish-web: REFUSED $VERSION_ID is the files version of main ${PROMOTE_SHA:0:12}: it serves the shells that were" >&2
        echo "  live when it was built, so it is the first step of a promote and never the whole of one. Promote its pair:" >&2
        echo "  scripts/publish-web.sh --promote ${FINAL_ID:-<the final version id of that build>}" >&2
        exit 1
      fi
      FILES_ID="$(awk -F'\t' -v sha="$PROMOTE_SHA" '$3 == sha && $4 ~ /^files-(green|override)$/ { print $2 }' \
        "$VERSIONS_LOG" 2> /dev/null | tail -1)"
    fi
    # The live API skew check runs on every promote, including the rollback path: skipping it for an id this host
    # did not upload is what would let a web release that is ahead of undeployed pokoin-rust/ changes take traffic.
    # Such an id has no commit of its own, so the newest thing this host could be asked to serve — origin/main — is
    # what the live origins are checked against.
    if [ -n "$PROMOTE_SHA" ] && [ "$PROMOTE_SHA" != "-" ]; then
      skew_target="$PROMOTE_SHA"
    else
      echo "publish-web: version $VERSION_ID has no recorded commit; checking the live API against origin/main"
      skew_target=origin/main
    fi
    bash "$ROOT/scripts/lib/require-api-synced.sh" --repo-dir "$ROOT" "$skew_target"
    if [ -n "$FILES_ID" ]; then
      echo "publish-web: main ${PROMOTE_SHA:0:12} adds files $WEB_ORIGIN does not answer yet, so the files version $FILES_ID goes first"
      "${WRANGLER_CMD[@]}" versions deploy "$FILES_ID@100%" --name pokoin-web -y
      record_version "$FILES_ID" "$PROMOTE_SHA" promoted-files
      if node "$TWO_STEP" wait --release "${PROMOTE_SHA:0:12}" --origin "$WEB_ORIGIN" \
        --started-at "$(date -u +%s)" --min-wait-s "$WAIT_MIN_S" --rounds "$WAIT_ROUNDS" \
        --timeout-s "$WAIT_TIMEOUT_S" --concurrency "$WAIT_CONCURRENCY"; then
        "${WRANGLER_CMD[@]}" versions deploy "$VERSION_ID@100%" --name pokoin-web -y
        record_version "$VERSION_ID" "$PROMOTE_SHA" "$PROMOTE_KIND"
        echo "publish-web: promoted $VERSION_ID (main ${PROMOTE_SHA:0:12}) after its files version $FILES_ID"
      else
        echo "publish-web: STOPPED: the files version $FILES_ID is live and $VERSION_ID was not promoted." >&2
        echo "  $WEB_ORIGIN did not answer every new file of main ${PROMOTE_SHA:0:12} in $WAIT_ROUNDS rounds in a row within" >&2
        echo "  $WAIT_TIMEOUT_S s of promoting it. Nothing is broken: the site serves the shells it served before, now with" >&2
        echo "  the new files under them. Now either" >&2
        echo "    scripts/publish-web.sh --promote $VERSION_ID   # runs the wait again, then this promote" >&2
        echo "    scripts/publish-web.sh --promote <older id>    # or back to the release before it" >&2
        echo "  (docs/WEB_HOST.md, \"When a promote stops half-way\")." >&2
        exit 1
      fi
    else
      if [ -n "$PROMOTE_SHA" ] && [ "$PROMOTE_SHA" != "-" ] \
        && awk -F'\t' -v sha="$PROMOTE_SHA" '$3 == sha && $4 == "files-none" { found = 1; exit } END { exit !found }' \
          "$VERSIONS_LOG" 2> /dev/null; then
        echo "publish-web: main ${PROMOTE_SHA:0:12} added no file $WEB_ORIGIN lacked, so $VERSION_ID is promoted in one step"
      else
        echo "publish-web: no files version is recorded for this build, so $VERSION_ID is promoted in one step (an older" \
          "version, or one uploaded before the two steps)"
      fi
      "${WRANGLER_CMD[@]}" versions deploy "$VERSION_ID@100%" --name pokoin-web -y
      record_version "$VERSION_ID" "$PROMOTE_SHA" "$PROMOTE_KIND"
    fi
    exit 0
    ;;
  --build-only)
    mode=build
    shift
    ;;
esac

exec 9>"${POKOIN_WEB_PUBLISH_LOCK:-/tmp/pokoin-web-publish.lock}"
flock 9

git fetch -q origin main
SHA="$(git rev-parse --verify "${1:-origin/main}^{commit}")"
# --build-only may build any commit (a branch to preview); uploads only origin/main.
if [ "$mode" = upload ] && ! git merge-base --is-ancestor "$SHA" origin/main; then
  echo "publish-web: $SHA is not on origin/main" >&2
  exit 1
fi
CI_RESULT=
if [ "$mode" = upload ]; then
  # Uploads only a commit whose required GitHub checks are green, and only from a checkout whose own scripts are
  # origin/main's (docs/CI.md, "Deploy gate").
  POKOIN_CI_CALLER=publish-web bash "$ROOT/scripts/require-ci-green.sh" --repo-dir "$ROOT" \
    --caller-script "$ROOT/scripts/publish-web.sh" \
    --caller-script "$ROOT/scripts/lib/require-api-synced.sh" "$SHA"
  bash "$ROOT/scripts/lib/require-api-synced.sh" --repo-dir "$ROOT" "$SHA"
  CI_RESULT=green
  if [ -n "${POKOIN_CI_OVERRIDE:-}" ]; then CI_RESULT=override; fi
fi
SHORT="${SHA:0:12}"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/pokoin-web-publish.XXXXXX")"
if [ "$mode" = upload ]; then
  trap 'rm -rf "$WORK"' EXIT
fi
git archive "$SHA" | tar -x -C "$WORK"

(cd "$WORK" && scripts/build-web.sh)
node "$WORK/scripts/carry-web-release-chunks.mjs" "$WORK/dist-web" --release "$SHORT"
node "$WORK/scripts/write-cloudflare-web-routing.mjs" "$WORK/dist-web"

if [ "$mode" = build ]; then
  echo "built $SHORT in $WORK/dist-web"
  echo "preview: node $WORK/solid/scripts/preview.mjs --dist-web $WORK/dist-web --port <port>"
  echo "two-step: node $WORK/scripts/two-step-web-release.mjs check --dist $WORK/dist-web --release $SHORT --origin $WEB_ORIGIN"
  exit 0
fi

# Which HTML shells name /market/s/* files, and whether the live ones can be reused for a version
# that only adds files. A shell that cannot be read stops the upload: the files version is the only
# thing standing between a promote and the 404s of its first minute, and half a pair is worse than none.
if ! CHECK_OUT="$(node "$WORK/scripts/two-step-web-release.mjs" check --dist "$WORK/dist-web" \
  --release "$SHORT" --origin "$WEB_ORIGIN")"; then
  echo "publish-web: REFUSED the upload of main $SHORT: no files version could be prepared for it (docs/WEB_HOST.md)." >&2
  exit 1
fi
printf '%s\n' "$CHECK_OUT"
FILES_VERSION="$(printf '%s\n' "$CHECK_OUT" | grep -oE 'files-version (yes|no)' | tail -1 | awk '{print $2}')"
if [ -z "$FILES_VERSION" ]; then
  echo "publish-web: REFUSED the upload of main $SHORT: the check printed no files-version answer" >&2
  exit 1
fi

# The final version is uploaded first, so the first "Version ID:" and the first Version Preview URL
# of the output — what scripts/auto-deploy-rust.sh reads — are the version that will take traffic.
UPLOAD_OUT="$(cd "$WORK" && "${WRANGLER_CMD[@]}" versions upload -c wrangler.pokoin-web.jsonc --message "main $SHORT")"
printf '%s\n' "$UPLOAD_OUT"
VERSION_ID="$(version_id_of "$UPLOAD_OUT")"
if [ -z "$VERSION_ID" ]; then
  echo "pokoin-web: could not parse the version id from the upload output" >&2
  exit 1
fi
record_version "$VERSION_ID" "$SHA" "$CI_RESULT"

FILES_ID=
if [ "$FILES_VERSION" = yes ]; then
  node "$WORK/scripts/two-step-web-release.mjs" swap --dist "$WORK/dist-web" --to live
  FILES_OUT="$(cd "$WORK" && "${WRANGLER_CMD[@]}" versions upload -c wrangler.pokoin-web.jsonc --message "main $SHORT files")"
  printf '%s\n' "$FILES_OUT"
  node "$WORK/scripts/two-step-web-release.mjs" swap --dist "$WORK/dist-web" --to build
  FILES_ID="$(version_id_of "$FILES_OUT")"
  if [ -z "$FILES_ID" ]; then
    echo "publish-web: WARNING could not parse the files version id; --promote $VERSION_ID takes traffic in one step" >&2
  else
    record_version "$FILES_ID" "$SHA" "files-$CI_RESULT"
  fi
else
  # The line that tells a later promote this build needed no pair, as opposed to a version made before it.
  record_version - "$SHA" files-none
fi

echo "pokoin-web version $VERSION_ID (main $SHORT). Check the Version Preview URL above, then:"
echo "  scripts/publish-web.sh --promote $VERSION_ID"
if [ -n "$FILES_ID" ]; then
  echo "  that promotes the files version $FILES_ID first, waits until $WEB_ORIGIN answers every new file of"
  echo "  main $SHORT in three rounds in a row, then this one (docs/WEB_HOST.md, \"The two steps\")."
fi
