#!/usr/bin/env bash
# End-to-end test for host-config-backup.sh and host-config-restore.sh using a fresh age keypair.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
POKOIN_OPS="${POKOIN_OPS_BIN:-}"
if [[ -z "$POKOIN_OPS" ]]; then
  if [[ -x "$HOME/.local/bin/pokoin-ops" ]]; then
    POKOIN_OPS="$HOME/.local/bin/pokoin-ops"
  else
    POKOIN_OPS="$(command -v pokoin-ops)"
  fi
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/host-cfg-test.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# 1. Generate isolated test age keypair
POKOIN_BACKUP_AGE_IDENTITY="$TMP/test-age.key" \
POKOIN_BACKUP_AGE_RECIPIENTS_FILE="$TMP/test-age.pub" \
  "$POKOIN_OPS" backup keygen >/dev/null

# 2. Build realistic fixture config tree (including private key that MUST be excluded)
mkdir -p "$TMP/src/pokoin" "$TMP/src/systemd"
printf 'DATABASE_URL=postgres://secret@127.0.0.1/pokoin\n' > "$TMP/src/pokoin/alerts.env"
printf 'AGE-SECRET-KEY-SHOULD-NOT-BE-INCLUDED\n' > "$TMP/src/pokoin/backup-age.key"
printf '[Unit]\nDescription=Test\n' > "$TMP/src/systemd/test.service"
# Add >256 KB compressible payload so tar stream exceeds pipe buffer (catches grep -q SIGPIPE under pipefail)
for i in $(seq 1 200); do
  printf 'unit-%03d %0*d\n' "$i" 1500 0 > "$TMP/src/systemd/pad-${i}.conf"
done

# 3. Create encrypted snapshot
"$HERE/host-config-backup.sh" \
  --host testbox \
  --out-dir "$TMP/backups" \
  --recipients "$TMP/test-age.pub" \
  --identity "$TMP/test-age.key" \
  --pokoin-ops "$POKOIN_OPS" \
  --no-default-paths \
  --extra-path "$TMP/src/pokoin" \
  --extra-path "$TMP/src/systemd"

ARCHIVE="$(find "$TMP/backups/testbox" -name '*.tar.zst.age' | head -n 1)"
[[ -f "$ARCHIVE" ]] || { echo "FAIL: archive not created" >&2; exit 1; }
[[ -f "${ARCHIVE}.sha256" ]] || { echo "FAIL: sha256 sidecar missing" >&2; exit 1; }

# Verify permissions are 0600 and plaintext secret is NOT visible in ciphertext
MODE="$(stat -c%a "$ARCHIVE")"
[[ "$MODE" == "600" ]] || { echo "FAIL: expected mode 600, got $MODE" >&2; exit 1; }
if grep -q "postgres://secret" "$ARCHIVE"; then
  echo "FAIL: plaintext secret leaked in encrypted archive!" >&2
  exit 1
fi

# 4. Verify --list works and private backup-age.key was excluded
LIST_OUT="$("$HERE/host-config-restore.sh" \
  --latest "$TMP/backups/testbox" \
  --identity "$TMP/test-age.key" \
  --pokoin-ops "$POKOIN_OPS" \
  --list)"
echo "$LIST_OUT" | grep -q '"host": "testbox"' || { echo "FAIL: manifest host mismatch" >&2; exit 1; }
echo "$LIST_OUT" | grep -q 'alerts.env' || { echo "FAIL: alerts.env missing from archive" >&2; exit 1; }
if echo "$LIST_OUT" | grep -q 'backup-age.key'; then
  echo "FAIL: backup-age.key should have been excluded!" >&2
  exit 1
fi

# 5. Verify --target staged restore matches byte-for-byte
"$HERE/host-config-restore.sh" \
  --archive "$ARCHIVE" \
  --identity "$TMP/test-age.key" \
  --pokoin-ops "$POKOIN_OPS" \
  --target "$TMP/restored" >/dev/null

REL="${TMP#/}"
diff -u "$TMP/src/pokoin/alerts.env" "$TMP/restored/files/$REL/src/pokoin/alerts.env"
diff -u "$TMP/src/systemd/test.service" "$TMP/restored/files/$REL/src/systemd/test.service"

echo "PASS: host-config-backup.test.sh (encrypt, 0600, zero-plaintext, exclude-key, manifest, sha256, restore roundtrip)"
