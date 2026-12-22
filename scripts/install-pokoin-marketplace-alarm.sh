#!/usr/bin/env bash
# Install and enable the Pokoin Marketplace live browser + API alarm on an always-on host (nespc).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$UNIT_DIR"

cp "$ROOT/scripts/pokoin-marketplace-alarm.service" "$UNIT_DIR/pokoin-marketplace-alarm.service"
cp "$ROOT/scripts/pokoin-marketplace-alarm.timer" "$UNIT_DIR/pokoin-marketplace-alarm.timer"

# Ensure immediate email/Secretary alert in pokoin-notify@.service when the unit fails.
DROPIN="$UNIT_DIR/pokoin-notify@.service.d/75-important-jobs.conf"
if [ -f "$DROPIN" ] && ! grep -q 'marketplace-alarm' "$DROPIN"; then
  sed -i 's/TEST-alarm/marketplace-alarm|TEST-alarm/' "$DROPIN"
fi

systemctl --user daemon-reload
systemctl --user enable --now pokoin-marketplace-alarm.timer
echo "Installed and enabled pokoin-marketplace-alarm.timer in $UNIT_DIR"
systemctl --user status pokoin-marketplace-alarm.timer --no-pager || true
