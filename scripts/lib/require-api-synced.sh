#!/usr/bin/env bash
# Refuse to publish/promote a web commit when pokoin-rust/ has undeployed commits ahead of the live API.
#
#   scripts/lib/require-api-synced.sh [--repo-dir DIR] <target-commit>
#
# Environment:
#   POKOIN_API_HEALTH_URL   Health endpoint JSON with {"release":"<sha>"} (default: https://pokoin.com/health;
#                           also accepts file:///... for offline tests).
#   POKOIN_ALLOW_API_SKEW   Set to 1 only for an explicit emergency override.
set -euo pipefail

usage() {
  echo "usage: require-api-synced.sh [--repo-dir DIR] <target-commit>" >&2
  exit 2
}

REPO="."
TARGET=""
while [ $# -gt 0 ]; do
  case "$1" in
    --repo-dir)
      [ $# -ge 2 ] || usage
      REPO="$2"
      shift 2
      ;;
    -h|--help)
      usage
      ;;
    -*)
      usage
      ;;
    *)
      [ -z "$TARGET" ] || usage
      TARGET="$1"
      shift
      ;;
  esac
done

[ -n "$TARGET" ] || usage
TARGET_SHA="$(git -C "$REPO" rev-parse --verify "${TARGET}^{commit}")" \
  || { echo "require-api-synced: REFUSED unknown target commit: $TARGET" >&2; exit 1; }

if [ "${POKOIN_ALLOW_API_SKEW:-0}" = "1" ]; then
  echo "require-api-synced: WARNING POKOIN_ALLOW_API_SKEW=1 set — bypassing live API skew check for ${TARGET_SHA:0:12}" >&2
  exit 0
fi

HEALTH_URL="${POKOIN_API_HEALTH_URL:-https://pokoin.com/health}"
if ! HEALTH_JSON="$(curl -fsSL --max-time 10 "$HEALTH_URL" 2>/dev/null)"; then
  echo "require-api-synced: REFUSED cannot reach live API health endpoint ($HEALTH_URL)" >&2
  exit 1
fi

LIVE_SHA="$(printf '%s\n' "$HEALTH_JSON" | jq -r '.release // empty' 2>/dev/null || true)"
if ! [[ "$LIVE_SHA" =~ ^[0-9a-f]{7,40}$ ]]; then
  echo "require-api-synced: REFUSED live API health ($HEALTH_URL) did not return a valid release SHA" >&2
  exit 1
fi

if ! git -C "$REPO" cat-file -e "${LIVE_SHA}^{commit}" 2>/dev/null; then
  git -C "$REPO" fetch -q origin 2>/dev/null || true
fi
if ! git -C "$REPO" cat-file -e "${LIVE_SHA}^{commit}" 2>/dev/null; then
  echo "require-api-synced: REFUSED live API release $LIVE_SHA is not in git history" >&2
  exit 1
fi

LIVE_FULL="$(git -C "$REPO" rev-parse "${LIVE_SHA}^{commit}")"
UNDEPLOYED="$(git -C "$REPO" log --oneline "${LIVE_FULL}..${TARGET_SHA}" -- pokoin-rust/)"
if [ -n "$UNDEPLOYED" ]; then
  echo "require-api-synced: REFUSED web commit ${TARGET_SHA:0:12} requires undeployed pokoin-rust/ commit(s) ahead of live API ${LIVE_FULL:0:12}:" >&2
  printf '%s\n' "$UNDEPLOYED" | sed 's/^/  /' >&2
  echo "Deploy the Rust API to pi-home (and nespc overflow) first:" >&2
  echo "  scripts/build-pokoin-rust-release.sh && scripts/deploy-pokoin-rust.sh" >&2
  echo "Emergency override: POKOIN_ALLOW_API_SKEW=1" >&2
  exit 1
fi

echo "require-api-synced: OK (live API ${LIVE_FULL:0:12} has all pokoin-rust/ changes through ${TARGET_SHA:0:12})"
