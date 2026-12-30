# Pokoin Industry-Standard Monitoring Stack

Ultra-lightweight CNCF Prometheus + Alertmanager + Grafana stack deployed on `nespc`, with native compiled exporters on every host and a ~2.7 MB RSS Rust Alertmanager webhook relay (`tools/am-relay`).

## Components
- **Prometheus (`v3.2.1`)** on `127.0.0.1:9090` — 15s scrape, 30d / 5 GB TSDB retention, declarative alert rules (`prometheus/alerts.yml`) with `for:` duration hysteresis.
- **Alertmanager (`v0.28.1`)** on `127.0.0.1:9093` — grouping, deduplication, inhibition (`InstanceDown` inhibits host alerts; `PostgresDown` inhibits Postgres alerts), native SMTP (`mail.pokoin.com:587`), and webhook routing to `am-relay`.
- **`am-relay` (`tools/am-relay`, Rust)** on `127.0.0.1:9095` — ~2.7 MB RSS binary forwarding `Watchdog` heartbeats to Healthchecks.io (`pokoin-prometheus-watchdog`) and `severity=critical` alerts to Secretary/Lucina (`/v1/notify`).
- **`node_exporter` (`v1.9.1`)** — deployed on `nespc` (`127.0.0.1:9100`), `pi-home` (`192.168.178.46:9100`), `p2` (`100.115.15.36:9100`), and `surya` (`100.79.160.38:9100`) with `--collector.systemd` and native `/proc/mounts` read-only filesystem checks.
- **`blackbox_exporter` (`v0.26.0`)** on `127.0.0.1:9115` — probes `api.pokoin.com/healthz`, `pokoin.com/pokemon/marketplace`, `cdn.pokoin.com`, and CardRails API (`127.0.0.1:18200/healthz`), including TLS expiry.
- **`postgres_exporter` (`v0.16.0`)** on `127.0.0.1:9187` — monitors `pokoin-marketplace-postgres-15t` connections, up state, and replication slots.
- **Grafana (`11.5.2`)** on `http://100.96.218.60:3000` (Tailscale-only) — auto-provisioned Prometheus + Alertmanager datasources and Pokoin Fleet Overview dashboard.
- **Textfile collector (`scripts/nespc-textfile-metrics.sh`)** — runs every 60s on `nespc` to export `systemd --user` failed units (ignoring `LoadState=not-found` ghost units), core Docker container state (no cAdvisor overhead), and backup freshness timestamps.

## Secrets
No secrets are stored in git. `alertmanager/alertmanager.yml.tmpl` is rendered on `nespc` into `~/services/monitoring/runtime/` (`0700`/`0600`) from `~/.config/pokoin/*`.
