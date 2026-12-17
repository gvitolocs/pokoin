#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
GATE="$HERE/require-api-synced.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

gitq() { git -c user.name=t -c user.email=t@example.invalid -c core.hooksPath= "$@"; }

gitq init -q "$T/repo"
mkdir -p "$T/repo/pokoin-rust" "$T/repo/market"
echo "v1" > "$T/repo/pokoin-rust/lib.rs"
echo "v1" > "$T/repo/market/app.js"
gitq -C "$T/repo" add -A
gitq -C "$T/repo" commit -q -m "c0: initial"
C0="$(gitq -C "$T/repo" rev-parse HEAD)"

echo "v2" > "$T/repo/market/app.js"
gitq -C "$T/repo" add -A
gitq -C "$T/repo" commit -q -m "c1: frontend-only change"
C1="$(gitq -C "$T/repo" rev-parse HEAD)"

echo "v2" > "$T/repo/pokoin-rust/lib.rs"
gitq -C "$T/repo" add -A
gitq -C "$T/repo" commit -q -m "c2: backend API change"
C2="$(gitq -C "$T/repo" rev-parse HEAD)"

echo "v3" > "$T/repo/market/app.js"
gitq -C "$T/repo" add -A
gitq -C "$T/repo" commit -q -m "c3: frontend using new API"
C3="$(gitq -C "$T/repo" rev-parse HEAD)"

write_health() { printf '{"ok":true,"release":"%s"}\n' "$1" > "$T/health.json"; }

# 1. Exact match passes
write_health "$C0"
POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C0" >/dev/null

# 2. Frontend-only commit ahead of live API passes
write_health "$C0"
POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C1" >/dev/null

# 3. Rollback to ancestor of live API passes
write_health "$C2"
POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C0" >/dev/null

# 4. Undeployed pokoin-rust/ commit is REFUSED
write_health "$C0"
if OUT="$(POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C3" 2>&1)"; then
  echo "FAIL: expected refusal when pokoin-rust/ is ahead of live API" >&2
  exit 1
fi
echo "$OUT" | grep -q "require-api-synced: REFUSED" || { echo "FAIL: missing REFUSED message: $OUT" >&2; exit 1; }
echo "$OUT" | grep -q "c2: backend API change" || { echo "FAIL: missing undeployed commit subject: $OUT" >&2; exit 1; }

# 5. Once live API catches up to C2, C3 (frontend-only after C2) passes
write_health "$C2"
POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C3" >/dev/null

# 6. Unreachable health endpoint fails closed
if POKOIN_API_HEALTH_URL="file://$T/missing.json" bash "$GATE" --repo-dir "$T/repo" "$C0" >/dev/null 2>&1; then
  echo "FAIL: expected fail-closed when health endpoint is unreachable" >&2
  exit 1
fi

# 7. Emergency override bypasses check
write_health "$C0"
POKOIN_ALLOW_API_SKEW=1 POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C3" >/dev/null 2>&1

echo "PASS: require-api-synced.test.sh (7/7 cases)"
