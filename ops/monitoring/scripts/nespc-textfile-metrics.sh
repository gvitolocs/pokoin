#!/usr/bin/env bash
# Lightweight atomic Prometheus node_exporter textfile collector for:
#  1) systemd --user units (ignoring LoadState=not-found ghost units)
#  2) core Docker containers (zero cadvisor overhead)
#  3) Pokoin backup freshness timestamps
set -euo pipefail

OUT_DIR="${NODE_EXPORTER_TEXTFILE_DIR:-$HOME/.local/state/node_exporter/textfile}"
mkdir -p "$OUT_DIR"
TMP="$OUT_DIR/pokoin_host.prom.$$"

{
  echo "# HELP node_user_systemd_unit_state User systemd unit failed state (1 = failed, loaded units only)."
  echo "# TYPE node_user_systemd_unit_state gauge"
  while read -r unit load active _rest; do
    [ -z "${unit:-}" ] && continue
    [ "$load" = "not-found" ] && continue
    val=0
    [ "$active" = "failed" ] && val=1
    printf 'node_user_systemd_unit_state{name="%s",state="failed"} %d\n' "$unit" "$val"
  done < <(systemctl --user list-units --type=service --all --no-legend --no-pager --plain)

  echo "# HELP pokoin_docker_container_running Core Docker container running state (1 = running, 0 = down)."
  echo "# TYPE pokoin_docker_container_running gauge"
  running=$(docker ps --format '{{.Names}}' 2>/dev/null || true)
  for cname in pokoin-marketplace-postgres-15t cardrails-api cardrails-postgres pokoin-leftover-cdn pokoin-k3s; do
    if printf '%s\n' "$running" | grep -qx "$cname"; then
      printf 'pokoin_docker_container_running{name="%s"} 1\n' "$cname"
    else
      printf 'pokoin_docker_container_running{name="%s"} 0\n' "$cname"
    fi
  done

  echo "# HELP pokoin_backup_last_success_timestamp_seconds Unix timestamp of last successful backup run."
  echo "# TYPE pokoin_backup_last_success_timestamp_seconds gauge"
  for pair in "pgdump:pokoin-pgdump.service" "host-config:pokoin-host-config-backup.service"; do
    label="${pair%%:*}"
    unit="${pair#*:}"
    result=$(systemctl --user show -p Result --value "$unit" 2>/dev/null || echo "")
    wall=$(systemctl --user show -p ExecMainExitTimestamp --value "$unit" 2>/dev/null || echo "")
    if [ "$result" = "success" ] && [ -n "$wall" ]; then
      epoch=$(date -d "$wall" +%s 2>/dev/null || echo 0)
      [ "$epoch" -gt 0 ] && printf 'pokoin_backup_last_success_timestamp_seconds{backup="%s"} %d\n' "$label" "$epoch"
    fi
  done
} > "$TMP"

mv "$TMP" "$OUT_DIR/pokoin_host.prom"
