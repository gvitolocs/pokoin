# Pokoin Fleet Disaster Recovery & PC Substitution Runbook

This runbook covers how to substitute any Pokoin host (`pi-home`, `nespc`, or `nezopt`) if its hardware or storage fails.

---

## 1. 3-2-1 Backup Architecture

Every critical dataset and host configuration is encrypted with **`age`** using the Pokoin fleet keypair (`~/.config/pokoin/backup-age.pub` / `backup-age.key`) via `pokoin-ops backup encrypt` / `decrypt` — no unencrypted archives ever touch disk or off-site storage.

| Asset | Primary Location | Off-Site Copy (Oracle) | Secondary Local Copy (MyBook 15 TB) | Schedule & Verification |
|---|---|---|---|---|
| **Pokoin Postgres DBs** (28 DBs) | `nespc` (`/home/nes/data/pokoin-backups`) | `oracle-backups:/home/ubuntu/pokoin-backup-copies` | `/home/nez/mnt/mybook/backups/fleet/pokoin-pgdump` | 6×/day (`pokoin-pgdump.timer`), live streaming replica on `pi-home` |
| **CardRails Postgres DB** | `nespc` (`/home/nes/data/cardrails-backups`) | `oracle-backups:/home/ubuntu/cardrails-backup-copies` | `/home/nez/mnt/mybook/backups/fleet/cardrails-pgdump` | Daily `05:10` (`cardrails-pgdump.timer`) |
| **`tcgprices` schema & links** (excl. raw `price_observations`) | `nespc` (`/home/nes/data/tcgprices-backups/meta`) | `oracle-backups:/home/ubuntu/tcgprices-meta-backups` | Mirrored via `nespc` | Daily `05:30` (`tcgprices-pgdump-meta.timer`) |
| **`tcgprices` full DB (59 GB)** | `nespc` (`tcgprices-postgres-15t`) | — (Oracle has 37 GB free) | `/home/nez/mnt/mybook/backups/tcgprices-dumps` | Weekly Sun `04:00 UTC` (`tcgprices-pgdump-full.timer`, keeps 4) |
| **Host configs: `nespc`** (`~/.config/pokoin`, 79 systemd units, `rclone.conf`, `~/.ssh`, `docker inspect`, manifests) | `nespc` (`/home/nes/data/host-config-backups/nespc`) | `oracle-backups:/home/ubuntu/host-config-backups/nespc` | `/home/nez/mnt/mybook/backups/fleet/host-configs/nespc` | Daily `04:45` + round-trip decrypt verify + Sentinel freshness check |
| **Host configs: `pi-home`** (`/etc/pokoin`, `/etc/cloudflared`, systemd units, `pg_hba.conf`, `postgresql*.conf`, SSH, `docker inspect`) | `nespc` (`/home/nes/data/host-config-backups/pi-home`) | `oracle-backups:/home/ubuntu/host-config-backups/pi-home` | `/home/nez/mnt/mybook/backups/fleet/host-configs/pi-home` | Daily `04:45` (pulled over SSH) + round-trip decrypt verify + Sentinel check |
| **Host configs: `nezopt`** (`~/.config/pokoin`, `~/secrets/pokoin-pg-ca`, systemd units, SSH config) | MyBook (`/home/nez/mnt/mybook/backups/fleet/host-configs/nezopt`) | `oracle-peer1:/home/ubuntu/host-config-backups/nezopt` | Primary on MyBook | Daily `03:40 UTC` (`pokoin-fleet-mirror-mybook.timer`) |
| **Sealed product cutouts & media** | `pi-home` (`/srv/pokoin`) | — | `nespc` leftover CDN + `nezopt` NVMe + MyBook | Synced on ingest/cutout runs |

### Recovery Key (`backup-age.key`)
- Present on **both `nespc` and `nezopt`** at `~/.config/pokoin/backup-age.key` (mode `0600`).
- **Keep one offline copy** in your password manager (or printed QR) so even losing both LAN machines at once still lets you decrypt every Oracle backup. To view it locally (never paste into chat/logs):
  ```bash
  cat ~/.config/pokoin/backup-age.key
  ```

---

## 2. Substituting `pi-home` (Est. 30–60 min)

While `pi-home` is down, **Cloudflare automatically serves traffic via `nespc`'s `pokoin-overflow` k3s pods**.

1. **Provision replacement Linux box** (Raspberry Pi 5 or any ARM64/x86_64 Linux box) with Docker, `zstd`, `rsync`, and assign LAN IP `192.168.178.46` in router DHCP.
2. **Install `pokoin-ops`** (from `nezopt:~/pokoin-deploy/pokoin-ops/{aarch64,x86_64}/pokoin-ops` or build with `scripts/backup/build-pokoin-ops.sh`):
   ```bash
   sudo install -o root -g root -m 0755 pokoin-ops /usr/local/bin/pokoin-ops
   ```
3. **Copy `backup-age.key` temporarily** to `/root/.config/pokoin/backup-age.key` (`chmod 600`) and copy the latest `host-config-pi-home-*.tar.zst.age` + `.sha256` from `nespc`, MyBook, or Oracle.
4. **Inspect & restore host configs** (`/etc/pokoin`, `/etc/cloudflared`, systemd units, `pg_hba.conf`, SSH):
   ```bash
   sudo ./scripts/backup/host-config-restore.sh --archive host-config-pi-home-*.tar.zst.age --list
   sudo ./scripts/backup/host-config-restore.sh --archive host-config-pi-home-*.tar.zst.age --apply
   sudo systemctl daemon-reload
   ```
   *(Remove `/root/.config/pokoin/backup-age.key` afterward if you don't want the identity key stored on the Pi.)*
5. **Rebuild Postgres streaming replica from `nespc` (`192.168.178.47:25433`)**:
   - Run `pg_basebackup` into `/srv/pokoin/postgres/pgdata` against `nespc`.
   - Re-apply the restored `pg_hba.conf` & `postgresql.auto.conf` from the staged host-config archive if `pg_basebackup` overwrote them!
   - Recreate `pokoin-marketplace-postgres-replica`, `pokoin-redis`, and `pokoin-scan` using the exact flags in `meta/docker-containers.json`.
6. **Sync media & cutouts** into `/srv/pokoin/` from `nespc` / MyBook.
7. **Deploy `pokoin-rust-api` binary** from `main` (`scripts/deploy-pi.sh`) and enable units:
   ```bash
   sudo systemctl enable --now pokoin-rust-api cloudflared cloudflared-cdn pokoin-sentinel.timer pokoin-digest.timer
   ```
8. **Verify**:
   ```bash
   sudo /usr/local/bin/pokoin-ops mail-config-check
   sudo /usr/local/bin/pokoin-ops sentinel --role pi --dry-run
   ```
   Confirm `replica.receiver OK`, `api.ready OK`, and `peer.192.168.178.47:25433 OK`.

---

## 3. Substituting `nespc` (Est. 1–2 hours; <30 min emergency failover onto `nezopt`)

### Emergency Failover (<30 min)
If `nespc` dies and you need Pokoin write traffic back immediately before buying/preparing a replacement PC:
- **Fastest option**: Use **`nezopt`** as the temporary primary (it already has Docker, `pokoin-ops`, `backup-age.key`, and the repo). Assign `192.168.178.47` (or update `pi-home`'s `primary_conninfo` & `POKOIN_SENTINEL_PEER_TCP`) and restore the latest `nespc` snapshot + Postgres dump below.
- **Zero-data-loss DB option**: `pi-home`'s replica is only ~0.2s behind `nespc` — `pg_ctl promote` on `pi-home` recovers even the last few minutes since the last `pokoin-pgdump` run.

### Full Replacement of `nespc`
1. **Provision replacement Linux PC** (Debian/Ubuntu), install Docker, `zstd`, `rclone`, `rsync`, `openssh-server`, and assign LAN IP **`192.168.178.47`** in router DHCP.
2. **Install `pokoin-ops`** into `~/.local/bin/pokoin-ops` and place `backup-age.key` at `~/.config/pokoin/backup-age.key` (`chmod 600`).
3. **Fetch latest `host-config-nespc-*.tar.zst.age`** from MyBook (`/home/nez/mnt/mybook/backups/fleet/host-configs/nespc/`) or Oracle (`oracle-backups:/home/ubuntu/host-config-backups/nespc/`).
4. **Restore all configs, env files, rclone, SSH keys, and 79 systemd units**:
   ```bash
   ./scripts/backup/host-config-restore.sh --archive host-config-nespc-*.tar.zst.age --target /tmp/nespc-inspect
   ./scripts/backup/host-config-restore.sh --archive host-config-nespc-*.tar.zst.age --apply
   systemctl --user daemon-reload
   ```
5. **Recreate Docker containers** using `/tmp/nespc-inspect/meta/docker-containers.json` (`pokoin-marketplace-postgres-15t`, `cardrails-postgres`, `tcgprices-postgres-15t`, `pokoin-leftover-cdn`, `cardrails-api`, `pokoin-k3s`, bridges).
6. **Restore Postgres databases**:
   - **Pokoin DBs**: decrypt from latest Oracle or MyBook `pokoin-pgdump` set:
     ```bash
     pokoin-ops backup decrypt pokoin_marketplace.dump.zst.age | zstd -d | docker exec -i pokoin-marketplace-postgres-15t psql -U postgres -d pokoin_marketplace
     ```
     (Or sync directly from `pi-home`'s streaming replica if newer!)
   - **CardRails DB**: decrypt from latest `cardrails-pgdump` set into `cardrails-postgres`.
   - **`tcgprices` DB**: decrypt weekly full dump from MyBook (`/home/nez/mnt/mybook/backups/tcgprices-dumps/`) or daily meta dump from Oracle (`tcgprices-meta-backups/`).
7. **Re-enable user timers** listed in `/tmp/nespc-inspect/meta/systemd-enabled-user.txt` (including `pokoin-sentinel.timer`, `pokoin-pgdump.timer`, `cardrails-pgdump.timer`, `pokoin-host-config-backup.timer`, `tcgprices-pgdump-meta.timer`).
8. **Verify**:
   ```bash
   ~/.local/bin/pokoin-ops mail-config-check
   ~/.local/bin/pokoin-ops sentinel --role nespc --dry-run
   ```
   Confirm `writer.connections OK`, `replication.standby OK`, `cdn.local OK`, `host-backup.nespc OK`, `host-backup.pi-home OK`.

---

## 4. Substituting `nezopt` (Est. 1 hour)
- Production Pokoin is unaffected if `nezopt` dies.
- Unplug the **15 TB MyBook USB drive**, connect it to the replacement Linux PC, unlock LUKS (`cryptsetup open`), and mount at `/home/nez/mnt/mybook`.
- Place `backup-age.key` at `~/.config/pokoin/backup-age.key` (`chmod 600`) and run `host-config-restore.sh --latest /home/nez/mnt/mybook/backups/fleet/host-configs/nezopt --apply` to recover `~/.config/pokoin`, `~/secrets/pokoin-pg-ca`, SSH config, and systemd user units.
- Re-install DR timers with `./scripts/backup/install-dr-timers.sh nezopt`.

---

## 5. Restore Drill (Run Quarterly)
Verify end-to-end decrypt + extraction without touching live files:
```bash
~/.local/lib/pokoin-backup/host-config-restore.sh \
  --latest /home/nez/mnt/mybook/backups/fleet/host-configs/nespc \
  --target /tmp/dr-drill-nespc
~/.local/lib/pokoin-backup/host-config-restore.sh \
  --latest /home/nez/mnt/mybook/backups/fleet/host-configs/pi-home \
  --target /tmp/dr-drill-pi
rm -rf /tmp/dr-drill-nespc /tmp/dr-drill-pi
```
