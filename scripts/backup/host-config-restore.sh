#!/usr/bin/env bash
# Inspect or restore an encrypted Pokoin host-config snapshot created by host-config-backup.sh.
set -euo pipefail
umask 077

usage() {
  cat <<'USAGE'
Usage: host-config-restore.sh (--archive <file.tar.zst.age> | --latest <dir>) (--list | --target <dir> | --apply) [options]

Options:
  --archive <file>     Specific .tar.zst.age archive to inspect/restore
  --latest <dir>       Pick the newest .tar.zst.age in <dir>
  --identity <file>    age identity key (default: $POKOIN_BACKUP_AGE_IDENTITY or ~/.config/pokoin/backup-age.key)
  --pokoin-ops <bin>   Path to pokoin-ops binary (default: auto-detected)
  --list               Verify checksum, print MANIFEST.json, and list archive contents (read-only)
  --target <dir>       Safely extract into staging directory <dir> (never modifies live system)
  --apply              Extract files/ onto live filesystem root '/' (use with care!)
  -h, --help           Show this help
USAGE
}

die() { echo "host-config-restore: $*" >&2; exit 1; }

ARCHIVE=""
LATEST_DIR=""
IDENTITY="${POKOIN_BACKUP_AGE_IDENTITY:-$HOME/.config/pokoin/backup-age.key}"
POKOIN_OPS="${POKOIN_OPS_BIN:-}"
MODE=""
TARGET_DIR=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --archive) ARCHIVE="${2:-}"; shift 2 ;;
    --latest) LATEST_DIR="${2:-}"; shift 2 ;;
    --identity) IDENTITY="${2:-}"; shift 2 ;;
    --pokoin-ops) POKOIN_OPS="${2:-}"; shift 2 ;;
    --list) MODE="list"; shift ;;
    --target) MODE="target"; TARGET_DIR="${2:-}"; shift 2 ;;
    --apply) MODE="apply"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
done

if [[ -n "$LATEST_DIR" ]]; then
  ARCHIVE="$(find "$LATEST_DIR" -maxdepth 1 -type f -name '*.tar.zst.age' | sort -r | head -n 1)"
  [[ -n "$ARCHIVE" ]] || die "no .tar.zst.age archives found in $LATEST_DIR"
fi

[[ -n "$ARCHIVE" && -f "$ARCHIVE" ]] || die "archive not found: ${ARCHIVE:-<none>}"
[[ -f "$IDENTITY" ]] || die "identity key not found: $IDENTITY"
[[ -n "$MODE" ]] || die "specify one of --list, --target <dir>, or --apply"

if [[ -z "$POKOIN_OPS" ]]; then
  if [[ -x "$HOME/.local/bin/pokoin-ops" ]]; then
    POKOIN_OPS="$HOME/.local/bin/pokoin-ops"
  elif command -v pokoin-ops >/dev/null 2>&1; then
    POKOIN_OPS="$(command -v pokoin-ops)"
  else
    die "pokoin-ops binary not found (pass --pokoin-ops)"
  fi
fi

# Verify sha256 sidecar if present
if [[ -f "${ARCHIVE}.sha256" ]]; then
  ( cd "$(dirname "$ARCHIVE")" && sha256sum -c "$(basename "$ARCHIVE").sha256" )
fi

decrypt_stream() {
  POKOIN_BACKUP_AGE_IDENTITY="$IDENTITY" "$POKOIN_OPS" backup decrypt "$ARCHIVE" | zstd -q -d
}

case "$MODE" in
  list)
    echo "=== MANIFEST.json ($ARCHIVE) ==="
    decrypt_stream | tar -xOf - ./MANIFEST.json
    echo "=== ARCHIVE CONTENTS ==="
    decrypt_stream | tar -tf -
    ;;
  target)
    [[ -n "$TARGET_DIR" ]] || die "--target requires a directory"
    mkdir -p "$TARGET_DIR"
    chmod 0700 "$TARGET_DIR"
    decrypt_stream | tar -C "$TARGET_DIR" -xf -
    echo "=== Restored staged copy to $TARGET_DIR ==="
    cat "$TARGET_DIR/MANIFEST.json"
    echo "Files extracted: $(find "$TARGET_DIR/files" -type f 2>/dev/null | wc -l | tr -d ' ')"
    ;;
  apply)
    STAGE="$(mktemp -d "${TMPDIR:-/tmp}/pokoin-restore-apply.XXXXXX")"
    chmod 0700 "$STAGE"
    trap 'rm -rf "$STAGE"' EXIT
    decrypt_stream | tar -C "$STAGE" -xf -
    echo "=== Applying snapshot ==="
    cat "$STAGE/MANIFEST.json"
    if [[ -d "$STAGE/files" ]]; then
      tar -C "$STAGE/files" -cf - . | tar -C / --no-overwrite-dir -xpf -
    fi
    echo "=== Apply complete. Review metadata and re-enable units ==="
    if [[ -f "$STAGE/meta/systemd-enabled-user.txt" ]]; then
      echo "User units previously enabled:"
      awk '{print "  systemctl --user enable " $1}' "$STAGE/meta/systemd-enabled-user.txt" | head -n 40
    fi
    if [[ -f "$STAGE/meta/systemd-enabled-system.txt" ]]; then
      echo "System units previously enabled (pokoin/cloudflared):"
      grep -E 'pokoin|cloudflared' "$STAGE/meta/systemd-enabled-system.txt" | awk '{print "  sudo systemctl enable " $1}' || true
    fi
    ;;
esac
