#!/usr/bin/env bash
# Encrypted pg_dump backup for tcgprices-postgres-15t:
#   --mode meta : Daily lightweight dump (~100 MB) excluding raw 51 GB price_observations -> nespc + Oracle
#   --mode full : Weekly full 59 GB dump streamed directly from nespc -> nezopt 15 TB MyBook (encrypted)
set -euo pipefail
umask 077

die() { echo "tcgprices-pgdump: $*" >&2; exit 1; }

MODE="meta"
OUT_DIR=""
NESPC_SSH=""
RCLONE_REMOTE=""
REQUIRE_MOUNT=""
RECIPIENTS="${POKOIN_BACKUP_AGE_RECIPIENTS_FILE:-$HOME/.config/pokoin/backup-age.pub}"
POKOIN_OPS="${POKOIN_OPS_BIN:-$HOME/.local/bin/pokoin-ops}"
KEEP=14

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mode) MODE="${2:-}"; shift 2 ;;
    --out-dir) OUT_DIR="${2:-}"; shift 2 ;;
    --nespc-ssh) NESPC_SSH="${2:-}"; shift 2 ;;
    --rclone-remote) RCLONE_REMOTE="${2:-}"; shift 2 ;;
    --require-mount) REQUIRE_MOUNT="${2:-}"; shift 2 ;;
    --recipients) RECIPIENTS="${2:-}"; shift 2 ;;
    --pokoin-ops) POKOIN_OPS="${2:-}"; shift 2 ;;
    --keep) KEEP="${2:-}"; shift 2 ;;
    *) die "unknown option: $1" ;;
  esac
done

[[ "$MODE" == "meta" || "$MODE" == "full" ]] || die "--mode must be meta or full"
[[ -f "$RECIPIENTS" ]] || die "recipients not found: $RECIPIENTS"
[[ -x "$POKOIN_OPS" ]] || die "pokoin-ops not found: $POKOIN_OPS"

if [[ -n "$REQUIRE_MOUNT" ]]; then
  mountpoint -q "$REQUIRE_MOUNT" || die "$REQUIRE_MOUNT is not mounted"
fi

if [[ -z "$OUT_DIR" ]]; then
  if [[ "$MODE" == "meta" ]]; then
    OUT_DIR="$HOME/data/tcgprices-backups/meta"
  else
    OUT_DIR="/home/nez/mnt/mybook/backups/tcgprices-dumps"
  fi
fi

mkdir -p "$OUT_DIR"
chmod 0700 "$OUT_DIR"

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT_FILE="$OUT_DIR/tcgprices-${MODE}-${STAMP}.sql.zst.age"

DUMP_CMD="docker exec tcgprices-postgres-15t pg_dump -U tcgprices --no-owner --no-privileges"
if [[ "$MODE" == "meta" ]]; then
  DUMP_CMD+=" --exclude-table-data=public.price_observations"
fi
DUMP_CMD+=" tcgprices"

if [[ -n "$NESPC_SSH" ]]; then
  ssh -n -o BatchMode=yes "$NESPC_SSH" "$DUMP_CMD" \
    | zstd -q -3 -T4 \
    | "$POKOIN_OPS" backup encrypt --recipients "$RECIPIENTS" --out "$OUT_FILE" --sha256
else
  # shellcheck disable=SC2086
  $DUMP_CMD \
    | zstd -q -6 -T2 \
    | "$POKOIN_OPS" backup encrypt --recipients "$RECIPIENTS" --out "$OUT_FILE" --sha256
fi

( cd "$OUT_DIR" && sha256sum -c "$(basename "$OUT_FILE").sha256" >/dev/null )

# Prune older snapshots
mapfile -t files < <(find "$OUT_DIR" -maxdepth 1 -type f -name "tcgprices-${MODE}-*.sql.zst.age" | sort -r)
idx=0
for f in "${files[@]}"; do
  if (( idx >= KEEP )); then
    rm -f "$f" "${f}.sha256"
  fi
  idx=$((idx + 1))
done

if [[ -n "$RCLONE_REMOTE" ]]; then
  rclone sync "$OUT_DIR" "$RCLONE_REMOTE" --transfers 2
fi

SIZE_MB=$(( ( $(stat -c%s "$OUT_FILE") + 1048575 ) / 1048576 ))
echo "tcgprices-pgdump ($MODE): $(basename "$OUT_FILE") (${SIZE_MB} MB)"
