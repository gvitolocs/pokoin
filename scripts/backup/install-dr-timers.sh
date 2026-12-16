#!/usr/bin/env bash
# Installs Pokoin fleet disaster-recovery scripts and systemd user timers on nespc or nezopt.
set -euo pipefail

ROLE="${1:-}"
[[ "$ROLE" == "nespc" || "$ROLE" == "nezopt" ]] || {
  echo "Usage: $0 <nespc|nezopt>" >&2
  exit 1
}

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
LIB_DIR="$HOME/.local/lib/pokoin-backup"
UNIT_DIR="$HOME/.config/systemd/user"

mkdir -p "$LIB_DIR" "$UNIT_DIR"
install -m 0755 \
  "$REPO/scripts/backup/host-config-backup.sh" \
  "$REPO/scripts/backup/host-config-restore.sh" \
  "$REPO/scripts/backup/fleet-mirror-mybook.sh" \
  "$REPO/scripts/backup/tcgprices-pgdump.sh" \
  "$LIB_DIR/"

if [[ "$ROLE" == "nespc" ]]; then
  for u in \
    pokoin-host-config-backup.service pokoin-host-config-backup.timer \
    tcgprices-pgdump-meta.service tcgprices-pgdump-meta.timer; do
    install -m 0644 "$REPO/deploy/systemd/$u" "$UNIT_DIR/$u"
  done
  systemctl --user daemon-reload
  systemctl --user enable --now pokoin-host-config-backup.timer tcgprices-pgdump-meta.timer
  echo "install-dr-timers: nespc timers installed & enabled"
else
  for u in \
    pokoin-fleet-mirror-mybook.service pokoin-fleet-mirror-mybook.timer \
    tcgprices-pgdump-full.service tcgprices-pgdump-full.timer; do
    install -m 0644 "$REPO/deploy/systemd/$u" "$UNIT_DIR/$u"
  done
  systemctl --user daemon-reload
  systemctl --user enable --now pokoin-fleet-mirror-mybook.timer tcgprices-pgdump-full.timer
  echo "install-dr-timers: nezopt timers installed & enabled"
fi
