#!/usr/bin/env bash
# Installs failure mail + dead-man pings + the sentinel for the Oracle (p2), run from nezopt.
# A host change that needs Giuseppe's OK first (docs/BACKUPS_AND_ALERTS.md).
#
#   scripts/backup/install-ops-oracle.sh
#
# Puts pokoin-ops in /usr/local/bin, the sentinel service + timer and their alert drop-ins in
# /etc/systemd/system, the type-wide OnFailure= drop-in (with a recursion guard for the notifier and
# the sentinel, asserted on the live host before the timer is enabled), and the journald size cap. The
# only thing it restarts is journald, to apply that cap; no application service is stopped, and the
# cardtrader refresh unit keeps running on its own timer.
set -euo pipefail
HOST="${POKOIN_ORACLE_HOST:-pokoin-marketplace}"
repo="$(cd "$(dirname "$0")/../.." && pwd)"
ops="$repo/deploy/ops/oracle"
bin="${POKOIN_OPS_DIST:-$HOME/pokoin-deploy/pokoin-ops}/x86_64/pokoin-ops"
SSH=(ssh -o BatchMode=yes -o ConnectTimeout=20 "$HOST")
die() { echo "install-ops-oracle: $*" >&2; exit 1; }
say() { echo "== $*"; }

# Files go to a private directory (mktemp -d, mode 0700) under the ssh user's home, removed when the script ends.
# The sha256 of every staged file is computed here and passed to the privileged step, which compares it and
# installs only from the staged copy. The staged binary is never executed.
stage=""
digests=()
stage_close() { [[ -z "$stage" ]] || "${SSH[@]}" "rm -rf -- $stage" >/dev/null 2>&1 || true; }
stage_open() {
  local dir
  # shellcheck disable=SC2016  # the remote shell expands $HOME
  dir="$("${SSH[@]}" 'mktemp -d "$HOME/.pokoin-stage.XXXXXXXX"')" || die "cannot create a staging directory on $HOST"
  [[ "$dir" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "unexpected staging path from $HOST"
  stage="$dir"
  trap stage_close EXIT
}
stage_put() { # <local file> <name in the staging directory>
  scp -q -o BatchMode=yes "$1" "$HOST:$stage/$2"
  digests+=("$2=$(sha256sum "$1" | cut -d' ' -f1)")
}
# run_remote: stdin is the step's script; it runs as root (sudo -n) after install-ops-lib.sh, with the
# staging directory and the digests as arguments.
run_remote() { { cat "$repo/scripts/backup/install-ops-lib.sh"; cat; } | "${SSH[@]}" "sudo -n -H bash -s -- $stage ${digests[*]}"; }

# Each staged unit name and where the root step installs it. The stage_put list below and the install
# loop in that step are the same set: a name missing on either side fails the step.

[[ -x "$bin" ]] || die "build first: scripts/backup/build-pokoin-ops.sh"
"${SSH[@]}" systemctl cat pokoin-cardtrader-daily-market-refresh.service >/dev/null || die "unit not found on $HOST"
stage_open
stage_put "$bin" pokoin-ops
stage_put "$ops/pokoin-notify@.service" pokoin-notify@.service
stage_put "$ops/pokoin-cardtrader-daily-market-refresh.service.d-alerts.conf" ct-alerts.conf
stage_put "$ops/pokoin-sentinel.service" pokoin-sentinel.service
stage_put "$ops/pokoin-sentinel.timer" pokoin-sentinel.timer
stage_put "$ops/service.d-90-alert.conf" service-90-alert.conf
stage_put "$ops/pokoin-notify@.service.d-90-alert.conf" notify-90-alert.conf
stage_put "$ops/pokoin-sentinel.service.d-90-alert.conf" sentinel-90-alert.conf
stage_put "$repo/deploy/ops/journald-50-pokoin-size.conf" journald-50-pokoin-size.conf
# The root step copies each staged file into its own root-owned directory (mktemp -d, mode 0700, under root's
# home, removed on exit) and verifies the copies; the ssh user's staging directory is only the transport.
# First step: check the mail keys in the host's alert configuration files before anything is installed.
run_remote <<'REMOTE' || die "install refused (see above); nothing was installed"
set -euo pipefail
stage="$1"; shift
work="$(mktemp -d "$HOME/.pokoin-root.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
copy_verified "$stage" "$work" "$@"
mail_keys_check
REMOTE
if ! "${SSH[@]}" sudo -n test -f /etc/pokoin/alerts.env; then
  key="$(grep -E '^(POKOIN_UPTIME_RESEND_API_KEY|RESEND_API_KEY)=' "$HOME/.config/pokoin/uptime-mail.env" | head -1 | cut -d= -f2- | tr -d "\"'")"
  [[ -n "$key" ]] || die "no Resend key in ~/.config/pokoin/uptime-mail.env"
  hc="$(grep -E '^POKOIN_HC_PING_KEY=' "$HOME/.config/pokoin/alerts.env" 2>/dev/null | cut -d= -f2- || true)"
  # The two mail keys are written as comments, so they define nothing and cannot shadow a later file: the owner
  # removes the # and fills them in (the install check refuses until then).
  printf 'RESEND_API_KEY=%s\nPOKOIN_HC_PING_KEY=%s\nPOKOIN_HC_SLUG_PREFIX=oracle-\n# Required: the only place the alert recipient comes from. Without it pokoin-ops refuses to send mail.\n# POKOIN_ALERT_MAIL_TO=\n# Required: the sender shown on alert mail (a verified sender for the mail provider).\n# POKOIN_ALERT_MAIL_FROM=\n' "$key" "$hc" \
    | "${SSH[@]}" 'sudo -n install -d -m 755 /etc/pokoin && sudo -n sh -c "umask 077; cat > /etc/pokoin/alerts.env"'
fi
say "units and drop-ins → $HOST"
run_remote <<'REMOTE' || die "install refused (see above); nothing was installed"
set -euo pipefail
stage="$1"; shift
work="$(mktemp -d "$HOME/.pokoin-root.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
copy_verified "$stage" "$work" "$@"
install -o root -g root -m 755 "$work/pokoin-ops" /usr/local/bin/pokoin-ops
# Every staged unit file and its destination; install -D creates each drop-in directory.
for pair in \
  "pokoin-notify@.service=/etc/systemd/system/pokoin-notify@.service" \
  "pokoin-sentinel.service=/etc/systemd/system/pokoin-sentinel.service" \
  "pokoin-sentinel.timer=/etc/systemd/system/pokoin-sentinel.timer" \
  "ct-alerts.conf=/etc/systemd/system/pokoin-cardtrader-daily-market-refresh.service.d/alerts.conf" \
  "service-90-alert.conf=/etc/systemd/system/service.d/90-alert.conf" \
  "notify-90-alert.conf=/etc/systemd/system/pokoin-notify@.service.d/90-alert.conf" \
  "sentinel-90-alert.conf=/etc/systemd/system/pokoin-sentinel.service.d/90-alert.conf" \
  "journald-50-pokoin-size.conf=/etc/systemd/journald.conf.d/50-pokoin-size.conf"; do
  install -D -m 644 "$work/${pair%%=*}" "${pair#*=}"
done
systemctl daemon-reload
# Restarting journald applies the size cap; it loses no journal (the files are on disk).
systemctl restart systemd-journald
# Proves the role, the binary and the mail configuration without sending anything.
pokoin-ops sentinel --role oracle --dry-run
# The recursion guard, asserted on the live host and before the timer that could fire it is enabled:
# the type-wide service.d/90-alert.conf gives every service an OnFailure=, and only the two drop-ins
# installed above take it away again. A unit that still alerts on its own failure mails about a
# failed alert, and a sentinel that alerts is the loudest thing on a host that exists to alert.
for guarded in pokoin-notify@_.service pokoin-sentinel.service; do
  leftover="$(systemctl show "$guarded" -p OnFailure --value)"
  [[ -z "$leftover" ]] || { echo "recursion guard: $guarded still has OnFailure=$leftover; the timer is not enabled" >&2; exit 1; }
done
systemctl enable --now pokoin-sentinel.timer
systemctl list-timers pokoin-sentinel.timer --no-pager
REMOTE
"${SSH[@]}" /usr/local/bin/pokoin-ops --version
"${SSH[@]}" 'systemctl show pokoin-cardtrader-daily-market-refresh.service -p OnFailure -p ExecStartPre --no-pager | cut -c1-160'
# The type-wide drop-in reaches every service, so the sentinel must show no OnFailure= of its own.
"${SSH[@]}" 'systemctl show pokoin-sentinel.service -p OnFailure --no-pager | cut -c1-160'
"${SSH[@]}" 'ls /etc/systemd/system/service.d /etc/systemd/system/pokoin-notify@.service.d /etc/systemd/system/pokoin-sentinel.service.d'
"${SSH[@]}" 'journalctl --disk-usage'
