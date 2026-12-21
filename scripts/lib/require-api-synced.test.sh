#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
GATE="$HERE/require-api-synced.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
# Cases 1-8 and 15 check the live API through ONE endpoint (a file:// health fixture), which the gate accepts only
# when that is stated; case 15 shows what happens without this line. Cases 9-14 leave the endpoint unset and probe
# both origins over a fake ssh.
export POKOIN_API_ALLOW_SINGLE_ORIGIN=1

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

# The two-origin path: a fake ssh answers the pi-home and nespc-overflow probes. Deleting the reply file (or leaving
# the fail marker) is what an unreachable host looks like from the gate's side.
mkdir -p "$T/bin"
cat > "$T/bin/ssh" << 'FAKE'
#!/usr/bin/env bash
out=""
fail=""
for a in "$@"; do
  if [ -n "${POKOIN_API_PI_SSH:-}" ] && [ "$a" = "$POKOIN_API_PI_SSH" ]; then out="$FAKE_SSH_DIR/pi.out"; fail="$FAKE_SSH_DIR/pi.fail"; fi
  if [ -n "${POKOIN_API_OVERFLOW_SSH:-}" ] && [ "$a" = "$POKOIN_API_OVERFLOW_SSH" ]; then out="$FAKE_SSH_DIR/ov.out"; fail="$FAKE_SSH_DIR/ov.fail"; fi
done
if [ -z "$out" ] || [ ! -f "$out" ] || [ -e "$fail" ]; then exit 255; fi
cat "$out"
FAKE
chmod +x "$T/bin/ssh"
export FAKE_SSH_DIR="$T"

pi_release() { printf '{"ok":true,"release":"%s"}\n' "$1" > "$T/pi.out"; }
ov_release() { printf 'releases/%s\n' "$1" > "$T/ov.out"; }
drop_pi() { rm -f "$T/pi.out"; }
drop_ov() { rm -f "$T/ov.out"; }

# run_dual <target> [allow_single=0]: the two-origin path, no health endpoint, fake ssh on PATH.
run_dual() {
  local target="$1" allow="${2:-0}"
  env -u POKOIN_API_HEALTH_URL POKOIN_API_ALLOW_SINGLE_ORIGIN="$allow" \
    POKOIN_API_PI_SSH=pi-test POKOIN_API_OVERFLOW_SSH=ov-test \
    PATH="$T/bin:$PATH" bash "$GATE" --repo-dir "$T/repo" "$target"
}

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

# 8. The remediation command carries the full 40-character sha: nezopt-k3s.sh release exits 2 on a 12-character one.
write_health "$C0"
if OUT="$(POKOIN_API_HEALTH_URL="file://$T/health.json" bash "$GATE" --repo-dir "$T/repo" "$C3" 2>&1)"; then
  echo "FAIL: expected the refusal whose remediation is checked next" >&2
  exit 1
fi
PRINTED_SHA="$(printf '%s\n' "$OUT" | grep -oE 'nezopt-k3s\.sh release [0-9a-f]+' | head -1 | awk '{print $3}' || true)"
if [ "${#PRINTED_SHA}" != 40 ]; then
  echo "FAIL: the remediation command must print a 40-character sha, got '${PRINTED_SHA:-nothing}'" >&2
  exit 1
fi
if [ "$PRINTED_SHA" != "$C3" ]; then
  echo "FAIL: the remediation command prints $PRINTED_SHA, not the target $C3" >&2
  exit 1
fi

# 9. Both origins reachable and clean passes
pi_release "$C2"
ov_release "$C2"
run_dual "$C3" >/dev/null

# 10. One origin unreachable fails closed: a clean pi-home says nothing about the overflow
pi_release "$C2"
drop_ov
if OUT="$(run_dual "$C3" 2>&1)"; then
  echo "FAIL: expected fail-closed when nespc-overflow could not be probed" >&2
  exit 1
fi
echo "$OUT" | grep -q "require-api-synced: REFUSED" || { echo "FAIL: missing REFUSED message: $OUT" >&2; exit 1; }
echo "$OUT" | grep -q "nespc-overflow" || { echo "FAIL: the refusal does not name the unprobed origin: $OUT" >&2; exit 1; }
echo "$OUT" | grep -q "POKOIN_API_ALLOW_SINGLE_ORIGIN" || { echo "FAIL: the refusal does not name its opt-in: $OUT" >&2; exit 1; }

# 11. The same, with pi-home unreachable instead
pi_release "$C2"
ov_release "$C2"
drop_pi
if OUT="$(run_dual "$C3" 2>&1)"; then
  echo "FAIL: expected fail-closed when pi-home could not be probed" >&2
  exit 1
fi
echo "$OUT" | grep -q "pi-home" || { echo "FAIL: the refusal does not name the unprobed origin: $OUT" >&2; exit 1; }

# 12. Neither origin reachable fails closed without any single-origin opt-in
drop_pi
drop_ov
if OUT="$(run_dual "$C3" 2>&1)"; then
  echo "FAIL: expected fail-closed when neither origin could be probed" >&2
  exit 1
fi
echo "$OUT" | grep -q "pi-home and nespc-overflow" || { echo "FAIL: the refusal names neither origin: $OUT" >&2; exit 1; }

# 13. An origin behind on pokoin-rust/ is REFUSED even when the other one is clean
pi_release "$C2"
ov_release "$C0"
if OUT="$(run_dual "$C3" 2>&1)"; then
  echo "FAIL: expected refusal when nespc-overflow is behind pokoin-rust/" >&2
  exit 1
fi
echo "$OUT" | grep -q "ahead of nespc-overflow" || { echo "FAIL: the refusal does not name the lagging origin: $OUT" >&2; exit 1; }
echo "$OUT" | grep -q "c2: backend API change" || { echo "FAIL: missing undeployed commit subject: $OUT" >&2; exit 1; }

# 14. The stated single-origin opt-in accepts one verified origin, with a warning
pi_release "$C2"
drop_ov
if ! OUT="$(run_dual "$C3" 1 2>&1)"; then
  echo "FAIL: POKOIN_API_ALLOW_SINGLE_ORIGIN=1 should accept the origin that answered" >&2
  exit 1
fi
echo "$OUT" | grep -q "WARNING POKOIN_API_ALLOW_SINGLE_ORIGIN" || { echo "FAIL: missing the single-origin warning: $OUT" >&2; exit 1; }

# 15. A one-endpoint check needs that same opt-in, because it never looks at the other origin
write_health "$C2"
if OUT="$(env -u POKOIN_API_ALLOW_SINGLE_ORIGIN POKOIN_API_HEALTH_URL="file://$T/health.json" \
  bash "$GATE" --repo-dir "$T/repo" "$C3" 2>&1)"; then
  echo "FAIL: expected refusal for a single endpoint without POKOIN_API_ALLOW_SINGLE_ORIGIN=1" >&2
  exit 1
fi
echo "$OUT" | grep -q "POKOIN_API_ALLOW_SINGLE_ORIGIN" || { echo "FAIL: the refusal does not name its opt-in: $OUT" >&2; exit 1; }

echo "PASS: require-api-synced.test.sh (15/15 cases)"
