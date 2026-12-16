#!/usr/bin/env bash
# Runs nightly on nezopt (while MyBook is mounted) for true 3-2-1 fleet disaster recovery:
#   1. Snapshots nezopt host configs + pokoin-pg-ca -> MyBook + Oracle
#   2. Mirrors nespc's encrypted host-config-backups (nespc + pi-home) -> MyBook
#   3. Mirrors newest 7 encrypted pokoin-backups & cardrails-backups dump sets from nespc -> MyBook
#   4. Runs real decryption verification on the newest mirrored nespc & pi-home snapshots
set -euo pipefail
umask 077

HERE="$(cd "$(dirname "$0")" && pwd)"
MYBOOK="${POKOIN_MYBOOK_MOUNT:-/home/nez/mnt/mybook}"
FLEET_DIR="${POKOIN_FLEET_MYBOOK_DIR:-$MYBOOK/backups/fleet}"
NESPC_SSH="${POKOIN_NESPC_SSH:-nes@192.168.178.47}"
ORACLE_SCP="${POKOIN_ORACLE_SCP:-oracle-peer1:/home/ubuntu/host-config-backups}"
KEEP_DUMP_SETS="${POKOIN_MYBOOK_KEEP_DUMP_SETS:-7}"

mountpoint -q "$MYBOOK" || { echo "fleet-mirror-mybook: $MYBOOK is not mounted" >&2; exit 1; }
mkdir -p "$FLEET_DIR/host-configs" "$FLEET_DIR/pokoin-pgdump" "$FLEET_DIR/cardrails-pgdump"

echo "=== 1. Snapshot nezopt host configs (MyBook + Oracle) ==="
"$HERE/host-config-backup.sh" \
  --host nezopt \
  --out-dir "$FLEET_DIR/host-configs" \
  --require-mount "$MYBOOK" \
  --scp-remote "$ORACLE_SCP"

echo "=== 2. Mirror nespc & pi-home host-config backups from nespc -> MyBook ==="
rsync -a --delete \
  "${NESPC_SSH}:/home/nes/data/host-config-backups/nespc/" \
  "$FLEET_DIR/host-configs/nespc/"
rsync -a --delete \
  "${NESPC_SSH}:/home/nes/data/host-config-backups/pi-home/" \
  "$FLEET_DIR/host-configs/pi-home/"

echo "=== 3. Mirror latest ${KEEP_DUMP_SETS} pokoin & cardrails encrypted DB dump sets -> MyBook ==="
mirror_latest_sets() {
  local remote_dumps="$1"
  local local_dest="$2"
  mapfile -t sets < <(ssh -n -o BatchMode=yes "$NESPC_SSH" \
    "ls -1dt '${remote_dumps}'/20* 2>/dev/null | head -n ${KEEP_DUMP_SETS} | xargs -r -n1 basename")
  for s in "${sets[@]}"; do
    [[ -n "$s" ]] || continue
    mkdir -p "$local_dest/$s"
    rsync -a "${NESPC_SSH}:${remote_dumps}/${s}/" "$local_dest/$s/"
  done
  # Prune local sets older than KEEP_DUMP_SETS
  mapfile -t local_sets < <(find "$local_dest" -maxdepth 1 -mindepth 1 -type d -name '20*' | sort -r)
  local idx=0
  for d in "${local_sets[@]}"; do
    if (( idx >= KEEP_DUMP_SETS )); then
      rm -rf "$d"
    fi
    idx=$((idx + 1))
  done
}

mirror_latest_sets "/home/nes/data/pokoin-backups/dumps" "$FLEET_DIR/pokoin-pgdump"
mirror_latest_sets "/home/nes/data/cardrails-backups/dumps" "$FLEET_DIR/cardrails-pgdump"

echo "=== 4. Decrypt-verify latest mirrored nespc & pi-home snapshots ==="
for h in nespc pi-home nezopt; do
  "$HERE/host-config-restore.sh" --latest "$FLEET_DIR/host-configs/$h" --list >/dev/null
  echo "verified decrypt OK: $h"
done
echo "fleet-mirror-mybook: complete"
