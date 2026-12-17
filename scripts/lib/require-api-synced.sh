#!/usr/bin/env bash
# Refuse to publish/promote a web commit when pokoin-rust/ has undeployed commits ahead of the live API.
#
#   scripts/lib/require-api-synced.sh [--repo-dir DIR] <target-commit>
#
# Reads live release SHA(s) from either:
#   - JSON `{"release":"<sha>"}` when POKOIN_API_HEALTH_URL is a file:// URL or returns JSON with .release
#   - HTTP `x-pokoin-release` header from cache-busted probes against POKOIN_API_HEALTH_URL
#     (default: https://pokoin.com/api/marketplace-expansion-page?hero=1&limit=1, probed 4x to cover both
#     pi-home and nespc overflow connectors behind Cloudflare Tunnel).
#
# Environment:
#   POKOIN_API_HEALTH_URL   Endpoint to probe (default: https://pokoin.com/api/marketplace-expansion-page?hero=1&limit=1)
#   POKOIN_API_PROBES       Number of cache-busted HTTP probes (default: 4; forced to 1 for file://)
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

DEFAULT_URL="https://pokoin.com/api/marketplace-expansion-page?hero=1&limit=1"
HEALTH_URL="${POKOIN_API_HEALTH_URL:-$DEFAULT_URL}"
PROBES="${POKOIN_API_PROBES:-4}"
if [[ "$HEALTH_URL" == file://* ]]; then
  PROBES=1
fi

read_release_once() {
  local url="$1"
  local probe_idx="$2"
  if [[ "$url" == file://* ]]; then
    local body
    body="$(curl -fsSL --max-time 10 "$url" 2>/dev/null)" || return 1
    printf '%s\n' "$body" | jq -r '.release // empty' 2>/dev/null || true
    return 0
  fi

  local sep='?'
  [[ "$url" == *\?* ]] && sep='&'
  local busted; busted="${url}${sep}_cb=$(date +%s)-${probe_idx}-$$"
  local hdr_file body_file
  hdr_file="$(mktemp)"
  body_file="$(mktemp)"
  if ! curl -fsSL --max-time 10 -D "$hdr_file" -o "$body_file" "$busted" 2>/dev/null; then
    rm -f "$hdr_file" "$body_file"
    return 1
  fi
  local rel=""
  rel="$(awk -F': *' 'tolower($1) == "x-pokoin-release" { gsub(/\r/, "", $2); print $2; exit }' "$hdr_file")"
  if [ -z "$rel" ]; then
    rel="$(jq -r '.release // empty' "$body_file" 2>/dev/null || true)"
  fi
  rm -f "$hdr_file" "$body_file"
  printf '%s\n' "$rel"
}

declare -A SEEN_RELEASES=()
for i in $(seq 1 "$PROBES"); do
  if ! LIVE_SHA="$(read_release_once "$HEALTH_URL" "$i")"; then
    echo "require-api-synced: REFUSED cannot reach live API endpoint ($HEALTH_URL)" >&2
    exit 1
  fi
  if ! [[ "$LIVE_SHA" =~ ^[0-9a-f]{7,40}$ ]]; then
    echo "require-api-synced: REFUSED live API ($HEALTH_URL) did not return a valid release SHA (got: ${LIVE_SHA:-<empty>})" >&2
    exit 1
  fi
  SEEN_RELEASES["$LIVE_SHA"]=1
done

CHECKED_LIST=()
for LIVE_SHA in "${!SEEN_RELEASES[@]}"; do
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
    echo "Deploy the Rust API to BOTH pi-home and nespc overflow first:" >&2
    echo "  scripts/build-pokoin-rust-release.sh && scripts/deploy-pokoin-rust.sh" >&2
    echo "  ssh nespc '~/pokoin-overflow/bin/nezopt-k3s.sh release ${TARGET_SHA:0:12}'" >&2
    echo "Emergency override: POKOIN_ALLOW_API_SKEW=1" >&2
    exit 1
  fi
  CHECKED_LIST+=("${LIVE_FULL:0:12}")
done

echo "require-api-synced: OK (live API ${CHECKED_LIST[*]} has all pokoin-rust/ changes through ${TARGET_SHA:0:12})"
