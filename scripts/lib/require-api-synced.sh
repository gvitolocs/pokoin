#!/usr/bin/env bash
# Refuse to publish/promote a web commit when pokoin-rust/ has undeployed commits ahead of the live API.
#
#   scripts/lib/require-api-synced.sh [--repo-dir DIR] <target-commit>
#
# Modes:
#   - Default (production deploys from nezopt): checks BOTH live origins directly and fails closed when either one
#     cannot be probed, so neither can lag behind unnoticed:
#     1. pi-home:        ssh pi-home 'curl -fsS http://127.0.0.1:18082/health' -> .release
#     2. nespc overflow: ssh nes@192.168.178.47 'readlink ~/pokoin-overflow/data/rust/current' -> releases/<sha>
#   - POKOIN_API_HEALTH_URL verifies ONE endpoint instead (file:// in tests, or a custom HTTP endpoint): the release
#     SHA is read from JSON `.release` or the HTTP `x-pokoin-release` header. Since it says nothing about the other
#     origin, it is accepted only with POKOIN_API_ALLOW_SINGLE_ORIGIN=1.
#   - With POKOIN_API_ALLOW_SINGLE_ORIGIN=1 and no SSH route to either host, the cache-busted HTTPS
#     x-pokoin-release probe of pokoin.com is tried as that one origin (ignoring the intentional "nez-k3s"
#     overflow label when a hex commit SHA is returned).
#
# Environment:
#   POKOIN_API_HEALTH_URL          Optional single endpoint override (accepts file:///... for tests).
#   POKOIN_API_PI_SSH              SSH target for pi-home (default: pi-home)
#   POKOIN_API_OVERFLOW_SSH        SSH target for nespc overflow (default: nes@192.168.178.47)
#   POKOIN_API_ALLOW_SINGLE_ORIGIN  Set to 1 to accept a check that covers one origin only.
#   POKOIN_ALLOW_API_SKEW          Set to 1 only for an explicit emergency override.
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

check_origin_sha() {
  local label="$1"
  local live_sha="$2"
  if ! [[ "$live_sha" =~ ^[0-9a-f]{7,40}$ ]]; then
    echo "require-api-synced: REFUSED $label did not return a valid release SHA (got: ${live_sha:-<empty>})" >&2
    exit 1
  fi
  if ! git -C "$REPO" cat-file -e "${live_sha}^{commit}" 2>/dev/null; then
    git -C "$REPO" fetch -q origin 2>/dev/null || true
  fi
  if ! git -C "$REPO" cat-file -e "${live_sha}^{commit}" 2>/dev/null; then
    echo "require-api-synced: REFUSED $label release $live_sha is not in git history" >&2
    exit 1
  fi
  local live_full undeployed
  live_full="$(git -C "$REPO" rev-parse "${live_sha}^{commit}")"
  undeployed="$(git -C "$REPO" log --oneline "${live_full}..${TARGET_SHA}" -- pokoin-rust/)"
  if [ -n "$undeployed" ]; then
    echo "require-api-synced: REFUSED web commit ${TARGET_SHA:0:12} requires undeployed pokoin-rust/ commit(s) ahead of $label (${live_full:0:12}):" >&2
    printf '%s\n' "$undeployed" | sed 's/^/  /' >&2
    echo "Deploy the Rust API to BOTH pi-home and nespc overflow first:" >&2
    echo "  scripts/build-pokoin-rust-release.sh && scripts/deploy-pokoin-rust.sh" >&2
    echo "  ssh nes@192.168.178.47 'POKOIN_REPO=\$HOME/Projects/pokoin ~/Projects/pokoin/scripts/nezopt-k3s.sh release ${TARGET_SHA}'" >&2
    echo "Emergency override: POKOIN_ALLOW_API_SKEW=1" >&2
    exit 1
  fi
  echo "require-api-synced: OK $label (${live_full:0:12}) has all pokoin-rust/ changes through ${TARGET_SHA:0:12}"
}

read_url_release() {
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
  local busted
  busted="${url}${sep}_cb=$(date +%s)-${probe_idx}-$$"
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

SINGLE_ORIGIN="${POKOIN_API_ALLOW_SINGLE_ORIGIN:-0}"

if [ -n "${POKOIN_API_HEALTH_URL:-}" ]; then
  if [ "$SINGLE_ORIGIN" != "1" ]; then
    echo "require-api-synced: REFUSED POKOIN_API_HEALTH_URL verifies one endpoint only: it says nothing about the other origin." >&2
    echo "  Unset POKOIN_API_HEALTH_URL to probe both live origins, or accept a one-origin check with POKOIN_API_ALLOW_SINGLE_ORIGIN=1." >&2
    exit 1
  fi
  if ! LIVE_SHA="$(read_url_release "$POKOIN_API_HEALTH_URL" 1)"; then
    echo "require-api-synced: REFUSED cannot reach live API endpoint ($POKOIN_API_HEALTH_URL)" >&2
    exit 1
  fi
  check_origin_sha "$POKOIN_API_HEALTH_URL" "$LIVE_SHA"
  exit 0
fi

PI_SSH="${POKOIN_API_PI_SSH:-pi-home}"
OVERFLOW_SSH="${POKOIN_API_OVERFLOW_SSH:-nes@192.168.178.47}"
PI_OK=0
OV_OK=0

if PI_JSON="$(ssh -n -o BatchMode=yes -o ConnectTimeout=5 "$PI_SSH" 'curl -fsS --max-time 5 http://127.0.0.1:18082/health' 2>/dev/null)"; then
  PI_SHA="$(printf '%s\n' "$PI_JSON" | jq -r '.release // empty' 2>/dev/null || true)"
  check_origin_sha "pi-home" "$PI_SHA"
  PI_OK=1
fi

if OV_LINK="$(ssh -n -o BatchMode=yes -o ConnectTimeout=5 "$OVERFLOW_SSH" 'readlink "$HOME/pokoin-overflow/data/rust/current"' 2>/dev/null)"; then
  OV_SHA="${OV_LINK##*/}"
  check_origin_sha "nespc-overflow" "$OV_SHA"
  OV_OK=1
fi

if [ "$PI_OK" = 1 ] && [ "$OV_OK" = 1 ]; then
  echo "require-api-synced: OK pi-home and nespc-overflow both verified for ${TARGET_SHA:0:12}"
  exit 0
fi

missing=""
[ "$PI_OK" = 1 ] || missing="pi-home"
[ "$OV_OK" = 1 ] || missing="${missing:+$missing and }nespc-overflow"

if [ "$SINGLE_ORIGIN" != "1" ]; then
  echo "require-api-synced: REFUSED $missing could not be probed over ssh — BOTH pi-home and nespc-overflow have to be verified." >&2
  echo "  Fix ssh to $PI_SSH and $OVERFLOW_SSH, or accept a one-origin check with POKOIN_API_ALLOW_SINGLE_ORIGIN=1." >&2
  echo "  Emergency override: POKOIN_ALLOW_API_SKEW=1" >&2
  exit 1
fi

if [ "$PI_OK" = 1 ] || [ "$OV_OK" = 1 ]; then
  echo "require-api-synced: WARNING POKOIN_API_ALLOW_SINGLE_ORIGIN=1 — $missing was never verified; the origin that was is clean through ${TARGET_SHA:0:12}" >&2
  exit 0
fi

# Off-LAN fallback: probe public HTTPS endpoint for a hex x-pokoin-release header (ignoring static "nez-k3s" label).
HTTPS_URL="https://pokoin.com/api/marketplace-expansion-page?hero=1&limit=1"
for i in 1 2 3 4 5; do
  if REL="$(read_url_release "$HTTPS_URL" "$i")" && [[ "$REL" =~ ^[0-9a-f]{7,40}$ ]]; then
    check_origin_sha "public-api" "$REL"
    exit 0
  fi
done

echo "require-api-synced: REFUSED could not verify live Rust API release from $PI_SSH, $OVERFLOW_SSH, or $HTTPS_URL" >&2
exit 1
