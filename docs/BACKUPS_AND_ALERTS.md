# Postgres backups and failure alerts

Status 2026-10-15: **repo side done, nothing installed.** Every host change below waits
for Giuseppe's OK, one step at a time (section 5). Nothing here is deployed by merging.

## 1. Why

Audit of 2026-10-15:

- The writer (`pokoin-marketplace-postgres-15t` on nezopt, 26 databases, ~19 GB) has
  `archive_mode=off`, `data_checksums=off`, `max_slot_wal_keep_size=-1` and no
  automated backup. The newest copy is a manual base backup from 2026-10-07 on mybook,
  which is attached to the same machine.
- The Pi streaming replica is the only second copy. It is async, and it replays mistakes
  (a bad `DELETE`) within a second.
- No job alerts anyone when it fails. Only `pokoin-uptime-mail` probes `/healthz`.
  Two production units are failed right now and nobody was told:
  - `pokoin-all-cardtrader-daily` was stopped by SIGTERM at 06:44 UTC on 2026-10-15,
    with the listing books at 925/3396.
  - `pokoin-site-map-refresh` has been failing since 2026-10-12: deploy-web stops with
    "production runs , which this repo does not have".

## 2. Design

| Piece | Where | What |
| --- | --- | --- |
| PITR | Pi | `archive_mode=always` on the **standby**. `archive_command` copies each WAL segment into `/srv/pokoin/postgres/wal-spool`. It only copies because wal-g (glibc) cannot run in the Alpine (musl) container. `pokoin-wal-push.timer` runs every minute and pushes the spool with `wal-g wal-push` (zstd, libsodium-encrypted). `pokoin-basebackup.timer` runs Sundays at 02:30 UTC: `wal-g backup-push` from the standby, then `delete retain FULL 3`. Recovery is possible to any point in the last 14–21 days. |
| Nightly dumps | nezopt → Pi | `pokoin-pgdump.timer` runs at 03:30 UTC. For each of the 26 databases plus globals, `pg_dump -Fc -Z0` runs inside the replica container over SSH. nezopt then compresses with zstd and encrypts with age, writing `mybook/pokoin-backups/dumps/<stamp>/`, and rclone copies the set to the `daily/` or `weekly/` prefix off-site. Retention keeps the 14 newest sets plus the 8 newest Sunday sets. The dump **refuses any server that is not in recovery**, so it never touches the writer. |
| Local PITR copy | nezopt | `pokoin-backup-mirror.timer` runs at 06:00 UTC: `rclone sync` of the wal-g bucket to mybook, using a read-only key. |
| Restore tests | nezopt | `pokoin-restore-test.timer` runs on the first Sunday of each month. (1) `backup verify` checks the sha256 of each file in the newest dump set, decrypts it, restores it into a throwaway container (`--network none`, data on mybook, capped at `POKOIN_RESTORE_MEMORY` / `POKOIN_RESTORE_CPUS` — 6g / 2 cpus by default), and compares row counts per table between the archive and the restored database. The archive counts come from its COPY blocks, so they are exact. (2) `backup pitr-test` fetches the newest wal-g base backup and every later WAL segment from the mirror, replays them, and requires a last replayed transaction less than 30 h old. It then reads every table with `count(*)`. Both send a pass or fail mail. |
| Restore verify (wal-g absent) | nezopt | `pokoin-restore-verify.timer` runs Sundays at 05:00 UTC (`Persistent=true`, up to 15 min randomized delay). It is the same restore test as above minus the PITR half: `backup verify` only. The installer enables it whenever the dump timer is enabled, but leaves it off when wal-g is configured — then `pokoin-restore-test.timer` already runs `backup verify`, so the dump set is never restored twice in a week. |
| Slot cap | writer | `max_slot_wal_keep_size = 50GB` (reload only). A Pi outage can then no longer fill nezopt's NVMe. After roughly 4 days down (~12 GB WAL/day), the slot is invalidated and the Pi needs a fresh base backup; the sentinel alerts long before that, at 40 GB. |
| Failure mail | all hosts | A `pokoin-notify@.service` template runs `pokoin-ops notify-unit`. It mails the unit's state and journal tail through our own Stalwart server over JMAP, or through the Resend key when the host has no JMAP settings (see *Which server sends an alert* below), to the recipient and from the sender set in the host's alert configuration, and pings the unit's dead-man check `/fail` as an independent second path. A 3 h per-unit cooldown folds repeat failures into the next mail. It is attached with `OnFailure=` drop-ins to `pokoin-rust-job@.service` and `pokoin-pi-watchdog` (Pi), to **every nezopt user service** through the type-wide `~/.config/systemd/user/service.d/90-alert.conf` (opt out with a same-named `<unit>.service.d/90-alert.conf` holding `OnFailure=`, as `pokoin-notify@` and `pokoin-uptime-mail` do), and to `pokoin-cardtrader-daily-market-refresh` (Oracle host `pokoin-marketplace`). Each failure is also pushed to the Secretary app (`POST /v1/notify`, see below). |
| TERM summary | repo | `scripts/run-all-cardtrader-daily.sh` traps SIGTERM/SIGINT. It still sends its CardTrader summary, marked `interrupted`. Stages report only once they have finished. The drop-in sets `TimeoutStopSec=120` so the summary has time to go out. |
| Dead-man pings | all hosts | healthchecks.io: one project and one ping key per host, one slug per timer (`ExecStartPre … start`, `ExecStartPost …` on success). `pokoin-ops hc-provision` creates every check with its period and grace from `tools/pokoin-ops/src/hc.rs`. Without a key the pings do nothing, so the drop-ins can go in first. |
| Sentinel | Pi + nezopt + Oracle | `pokoin-sentinel.timer` runs every 5 min (`pokoin-ops sentinel --role pi\|nezopt\|oracle`). **nezopt** checks: writer client connections (warn at 100, crit at 120), a streaming standby present in `pg_stat_replication`, replay lag over 60 s, slot `wal_status` lost/unreserved or more than 40 GB retained, free space on `/` below 40 GB, the newest pg_dump older than 30 h or mybook unmounted, the writer container against the `docker run` recorded for it (`writer-run.<name>`, one critical finding that lists every difference on the container's own row, see [POSTGRES_VERSION.md](POSTGRES_VERSION.md)), and failed system and user units. **Feeds** (`feeds.rs`): the newest day of each graph source warns once it is older than allowed — `feed.cardtrader-ask` and `feed.cardtrader-sold` 2 days, `feed.cardmarket-guide` 1, `feed.cardmarket-offers` 2, `feed.fx` 5, `feed.tcg-snapshot` 2, and `feed.tcg-graph` at most 2 days behind its source with no import range pending over 36 h for the advance. **Pi** checks: the replica is in recovery and its WAL receiver is streaming (if the receiver is down, nezopt is gone), replay lag, archiver failures plus the `.ready` backlog, the WAL spool backlog, API errors from `/metrics` (more than 25 new errors per run), disk on `/` and `/srv/pokoin` below 10 GB, failed units, and TCP to the writer. A problem mails after 2 consecutive bad runs (units and disk: 1), again on escalation, again every 6 h while it lasts, and once when it clears. Transient units (`systemd-run`) and desktop units are not reported. If a whole host dies, its sentinel's healthchecks ping stops. **Oracle** (p2) runs no Postgres, so it checks three things: the units that host exists to run (`POKOIN_SENTINEL_EXPECTED_SERVICES`, default `stalwart.service,caddy.service,poko-bot.service,hermes-poko.service,docker.service,tailscaled.service`, each asked with a 5 s bounded `systemctl is-active` — a unit that cannot be asked is crit, never an all-clear), free space on `/` (warn under 15 GB, crit under 8), and failed system units. Its state is its own file (`sentinel-oracle.json`), and its dead-man slug is `oracle-sentinel`: the same unit name on every host, told apart by `POKOIN_HC_SLUG_PREFIX` alone. |
| Idle suspend | nezopt | `nezopt-idle-guard.timer` (system, every 5 min) runs `pokoin-ops idle-guard`: it suspends the host after 30 min with no blocker and never inside 15 min of a boot, wake or resume. This is the right host to sleep: **`nezopt` is the on-demand AI/GPU/build box** (WoL wakes it, and a job that needs it wakes it), while the 24/7 Postgres writer is `nespc` ([DEPLOY.md](DEPLOY.md)) — so a sleeping `nezopt` does not move `pi-home`'s writer reachability or replication checks, and no sentinel on any of the three hosts depends on `nezopt` answering. The decision itself is the verified `ops_policy::idle_suspend_decision` (tools/pokoin-ops/verus/), and every probe **fails closed** — a probe that could not run counts as a blocker, so the host stays awake: `/run/nezopt-no-sleep` or `~/.local/state/nezopt-no-sleep`; a `sleep` lock taken to `block` in `systemd-inhibit --list`; `/proc` for a `qemu-system-`, `qodercli`, `rclone`, `rsync`, `pg_dump`, `pg_restore`, `wal-g`, `embed-new-`, `llama-server`, `cargo`, `rustc`, `blaze`, `gpu-lease`, `run-all-cardtrader-daily`, `fill-missing-artists` or a `pokoin-ops backup`/`restore-test` (never the guard's own pid or its parent's); a running lane, from the `lane-*.scope` directories with a non-empty `cgroup.procs` under `/sys/fs/cgroup/user.slice` (the kernel's own tree, so it answers the same for the root service and for the login user), from `systemctl --user list-units` when the guard runs as that user, and from a `qoder-lane`, `lane __runner` or `lane clean-exec` command line; a live pid in the `gpu-lease` ledger or the Qwen hold, read from `--lease-dir` (the unit names `/home/nez/.local/state/gpu-lease` because a root service must not guess the login user's `$HOME` — with no `--lease-dir` and `HOME=/root` it reports `root-home-unset`, and with the lease binary installed but its ledger directory gone, `gpu-lease-dir-missing`); and someone on the host from elsewhere, which `who` cannot say (no `/run/utmp` on a modern Ubuntu, and `ssh host cmd` without a PTY writes no record) so it asks `ss -Htn state established "( sport = :22 )"` for a live socket and `loginctl list-sessions` for a session that is not the seat0 desktop; and the 5-minute load average above 1.5. The idle and wake clocks live in `/var/lib/pokoin-ops/idle-guard.json`, written atomically; a gap over 10 min between two ticks can only be a sleep, so it reopens the grace window and drops the idle stamp — and because a five-minute sleep leaves no such gap, the first tick at or after the guard's own recorded suspend reopens it too. Before the suspend call it persists `idle_since=0` and the suspend time, because this process does not outlive it. `nezopt-cpufreq.service` (oneshot, `RemainAfterExit`) sets the `powersave` governor and the `balance_performance` EPP on every CPU and never touches `scaling_max_freq`; it **supersedes the older `nezopt-cpu-performance.service`** for those same knobs (`Conflicts=` stops it when this one starts, so disable `nezopt-cpu-performance.service` when enabling `nezopt-cpufreq.service`, and note that stopping it does not write the performance governor back). All three units are `ConditionHost=nezopt`, so a copy on another host is skipped rather than able to sleep it. The three files of `deploy/ops/nezopt-power/` are installed **by hand**, not by `install-ops-nezopt.sh`: a timer that can sleep the build host is the owner's decision, and that installer runs on the host it would suspend. `sudo systemctl disable --now nezopt-cpu-performance.service; sudo install -m 644 deploy/ops/nezopt-power/* /etc/systemd/system/ && sudo systemctl daemon-reload && sudo systemctl enable --now nezopt-cpufreq.service nezopt-idle-guard.timer`, and `POKOIN_OPS_DRY_RUN=1` in a drop-in makes the guard report its decision without acting on it. |
| Secretary push (nezopt) | nezopt | `sentinel --role nezopt` also watches what OnFailure cannot see: restart storms (NRestarts/RestartCount in the last hour, warn ≥ 3, crit ≥ 10), units and containers listed in `~/.config/pokoin/expected-active.txt` that are not running, `unless-stopped`/`always` containers that are stopped or unhealthy, failed k3s Jobs in `pokoin-overflow` new since the previous run (warn for 1 h), the live API pods of that namespace (`pods.rs`, one `kubectl get pods -o json` per run: no Ready replica of `pokoin-api`/`cloudflared` at all, a container `restartCount` that rose in the last hour with its `lastState.terminated.reason`, so an OOM kill is named, memory at or over 80 % of the pod's own limit, and pods left in phase Failed), the local target of every active `ssh -R` unit plus Infisical `:8088`, silent degradation in logs (`no CARDTRADER_AUTH_TOKEN`, `invalid_grant`, `moderation_failed`), timers whose last run failed, disks below 10 %/5 % free and CPU Tctl ≥ 90/95 °C sustained for 15 minutes (every 5-minute sample in that window; short build bursts do not alert). Pod memory comes from `kubectl top pods`, and when that cannot answer from the container cgroup `memory.current` read inside the k3s container; a pod that neither could measure is a digest warning, never an all-clear. Every run posts the full snapshot (healthy checks included) to `POST $POKOIN_SECRETARY_URL/v1/system/health`. A change into crit pushes `POST /v1/notify` once (`dedupKey` `<host>:<check id>`, route `/server-health`); the return to ok pushes one "recovered" with the same key. The first run only records a baseline. Token: `POKOIN_SECRETARY_TOKEN_FILE` (default `/home/nez/Projects/Lucina/private/lucina/secretary-service.token`); a missing token or an HTTP error is logged and never fails the run. |
| Phone alarm (nezopt) | nezopt | `sentinel --role nezopt` and `pi-health` finish every run with the alarm phase (`faults.rs`, `alarm.rs`): the health check of the shop and of CardRails, the containers of both groups, the disk checks of both machines, the stamps of the other program, and the queue written with what that run saw. `pokoin-alarm-send.service` is the one that calls the route: `POST $POKOIN_OPS_ALARM_URL/v1/monitor/alarm` with `Authorization: Bearer` from the one line of the credential `monitor.token` that `pokoin-alarm-send.service` loads from `~/.config/pokoin/monitor.token.cred`, read at the moment of sending. Six things reach the phone: `shop.down` and `cardrails.down`, `machines.single`, `disk.main` and `disk.web`, `containers.shop` and `containers.cardrails`, and the five `checks.` keys of the programs themselves. Each one is listed under "What rings the phone" below, with when it opens and when it ends. A fault says "fault" once, "reminder" every 4 h while it lasts and "over" once; what could not be sent stays in `alarms.json` (0600, one `flock`ed file the two checks and the sender share) and is retried by the next sender run, so every alarm reaches the route at least once and the route drops a repeat by its key. A check whose run left a message that was never tried starts the sender with `systemctl --user --no-block start pokoin-alarm-send.service` and does not wait for it; the sender's own timer runs every minute too, and one sender runs at a time. At most 10 calls a minute, 75 s for one call, 240 s for one sender run (room for three full calls), 20 s for the alarm work of a check run, and every command it runs is cut off by the same budget: `pi-health` leaves the container list or the CardRails check unasked when what is left of those 20 s is less than that probe's own limit, which changes no count and no time, and the disk checks of a `sentinel` run are cut off when the 20 s are over, which counts as a bad run of that check. The address must begin with `https://` (a plain one is taken only for this machine); with no usable address the alarm part of a run does nothing at all: no probe, no ask, no state file, no stamp, and `alarm-send` sends nothing and pings nothing. Every title and text is a constant of `faults.rs`: no address, host name or mount path, and no word taken from a log, a command or a setting. The end of a disk fault never promises a repaired disk: it says no new error was logged, or that the disk is writable again. `pokoin-ops alarm-test` sends one test message now, outside the queue, and exits 0 only when the route took it. It reads the credential the same way, so by hand it has to run inside a unit that loads it (N5). |
| Redis observe (Pi) | Pi | `pokoin-redis-observe.timer` runs `pokoin-ops redis-observe` at :05, :20, :35, :50 — one hour of the suggest cache's life. It asks the same 15 `(query, needle)` pairs plus the `p → pikachu` burst against `GET /api/marketplace-suggest`, reads `redis-cli INFO` (memory, stats, cpu, server) through `docker exec`, the host's own `/proc/meminfo`, the Meili delta unit, and counts `timeout` / `ECONNREFUSED` / `redis search` in the two API units' journal. One JSONL row lands in `/var/log/pokoin-redis-observe.jsonl` (newest 5 000 kept) and the scan start in `/var/lib/pokoin-redis-observe/state.json`. The journal is **streamed**, never captured: the window starts no older than `--max-lookback-secs` (1 h ceiling, so a state file left from Dec 12 cannot widen it), each line is counted into one reused buffer and `--max-journal-bytes` (32 MiB default) stops the read and kills `journalctl` mid-run with `journal_capped` recorded. That replaces `/usr/local/sbin/pokoin-redis-observe.py`, which ran `journalctl --since <stale>` with `capture_output=True`, held 3.9 GB in one string and set off the kernel's global OOM killer every 15 min on a 3.7 GB host. The unit is capped too (`MemoryMax=128M`, `Nice=10`). |

Everything new is one Rust binary, `tools/pokoin-ops` (own Cargo workspace, so the API
lockfile is untouched). The only shell is the archive command, which runs inside the
replica's BusyBox. Zero API latency cost:

- No new code runs in the API.
- The Pi does no compression for dumps.
- Its background work runs with `Nice`, `IOSchedulingClass=idle` and `CPUQuota`, and the
  base backup is rate-limited (`WALG_DISK_RATE_LIMIT` 30 MB/s, network 12 MB/s).

### Which server sends an alert

Pokoin runs its own Stalwart at `https://mail.pokoin.com` (JMAP at `/.well-known/jmap`, SMTP
submission on 465 and 587) with the account `no-reply@pokoin.com`, and that server is the
primary path of every alert. Resend stays the fallback, so a host with no Stalwart settings
still mails and nothing here needs a provider account to work.

Stalwart does not deliver by itself either: its host is the Oracle Cloud box `p2`, and Oracle blocks
outbound TCP `:25` on every new tenancy, so a direct MX delivery from there never leaves. Its outbound
relay is the smart host `smtp.resend.com`, which sends on Stalwart's behalf. So the Resend key is
needed on that host whichever path an alert takes — the fallback uses it directly, the primary one
one hop later.

- **`pokoin-ops`** (failure mail, sentinel, digest, restore tests — everything Rust):
  `POKOIN_ALERT_MAIL_JMAP_URL` (e.g. `https://mail.pokoin.com`) selects JMAP, with
  `POKOIN_ALERT_MAIL_USER` and `POKOIN_ALERT_MAIL_PASS` as the account. Either key may come
  under the uptime mailer's names `POKOIN_UPTIME_SMTP_USER` / `POKOIN_UPTIME_SMTP_PASS`,
  because they are the same mailbox. One login, three requests: the session document, one
  `Mailbox/get` + `Identity/get` query, then `Email/set` and `EmailSubmission/set` in a single
  call. The create and the submit go out exactly once, so a slow server cannot leave two copies
  of one alert in the box; only the read-only discovery calls are retried. The URL must be
  `https` (plain http is taken only for this host) because the login travels in one Basic header.
- **`scripts/pokoin-uptime-mail.sh`** (the `/healthz` probe, run from nezopt):
  `POKOIN_UPTIME_SMTP_HOST=mail.pokoin.com`, with `POKOIN_UPTIME_SMTP_PORT` (465 is implicit
  TLS, any other port upgrades with STARTTLS) and the same user and pass. A TLS or login failure
  ends the send there: it never continues in plaintext and, with the host set, it never falls
  through to a third party. Only when no host is set does it try Resend, then `sendmail`, then a
  direct MX delivery.
- **Where the settings live**: `/etc/pokoin/uptime-mail.env`, `/etc/pokoin/alerts.env`, the same
  two names under `~/.config/pokoin/`, and for the script `$ENV_FILE` last. A value already in
  the environment wins over every file (so a systemd `Environment=` line overrides them), and the
  first file that defines a key decides it. Every run reads the files again, so an edit needs no
  restart or reinstall.

### What rings the phone

`pi-health` runs every minute and `sentinel --role nezopt` every 5 min. Where a fault needs runs in
a row, one run that says otherwise starts that count again; where it needs a stretch of time, one
run that says otherwise ends the fault and forgets the time. Every title and text is a constant.

- `shop.down`: the public health check of the shop fails 2 runs of `pi-health` in a row (good is a
  2xx whose body says `ok` true). The first good run ends it.
- `cardrails.down`: `POKOIN_CARDRAILS_HEALTH_URL`, built into the program as
  `https://cardrails-api.pokoin.com/healthz` and asked with a 6 s limit, answers anything but 200
  for 3 runs in a row. A redirect is neither followed nor good, and the body says nothing. The
  first run that answers 200 ends it.
- `machines.single`: the web server stops answering the main server, and it ends when it answers
  again. A declared Pi maintenance window holds this one while it stands.
- `disk.main`, `disk.web`: a run finds a real disk mounted read-only, or a disk or file-system error
  in the kernel log of the last 15 min on that machine (the web server is asked over
  `POKOIN_PI_SSH` with one fixed read-only command). A run that finds neither ends it. The end says
  nothing was logged, or that the disk is writable again; it never says a disk was repaired.
- `containers.shop`, `containers.cardrails`: the shop group is the writer database and the
  overflow node, the CardRails group is its database and its service, and those four names are
  constants of the program rather than a setting. One `docker ps -a` list of the main server, asked
  with a 4 s limit, answers for both groups: a container runs only when its own row says `running`,
  and one that is missing from the list is not there at all. A group opens when it has been seen not
  all running without a break for more than 300 s. Every container of it running again ends it and
  forgets that time, and a list that cannot be read says nothing about either group.
- `checks.sentinel`, `checks.pi-health`: a run finds the other program's stamp in the state
  directory older than `POKOIN_CHECK_MAX_AGE_S` (600 s by default), counted from the first run that
  missed a stamp that is not there at all. The next run that finds it fresh ends it.
- `checks.main-disk`, `checks.web-disk`: that disk check cannot read what it needs, its mount table
  or its kernel log, 3 runs in a row (`checks.web-disk` only while the web server is meant to be
  reachable). The first run that reads both ends it.
- `checks.containers`: the container list cannot be read 3 runs of `pi-health` in a row, whether the
  command is missing, answered with an error or never answered within its 4 s. The first list that
  came in ends it.

`cardrails.down`, the `containers.` keys and the `checks.` keys open only once the machine has
been up for as long as a check is allowed to be old: these keys ring nothing in the minutes after a
boot, and `shop.down`, `machines.single` and the disk keys still can. What those runs counted and
the time they held are kept, so an outage still there when they are over is said by the next one.
Everything else the sentinel finds does not ring: it mails, it pushes to the Secretary app, it
pings the dead-man check, and the phone stays quiet.

### What the alarm route answers

The sender and the receiver of a phone alarm both run on the main server, and so does the address
they post to. When that machine is down, has lost power or its internet line, nothing runs at all:
no alarm goes out, none is kept for later either, and nothing on that machine can say so. That is
what this section does not cover. The only thing left is the outside check: the dead-man pings of
`pokoin-sentinel.timer`, `pokoin-pi-health.timer` and `pokoin-alarm-send.timer` stop, and
healthchecks.io mails from elsewhere. Everything below is about the faults the two programs could
see while they were running.

`pokoin-alarm-send.service` is the one run that calls the route, and it pings its own dead-man check
`nezopt-alarm-send` at the end of every run that held the sender's lock. That ping fails when a 401
is the last thing the route said about the token (only an answer that shows the token was taken ends
that memory, so a 5xx, a redirect and no answer at all leave it standing), when the credential cannot
be read, when a fault was refused and its short replacement was refused too, at every run until the
route takes that one, when `alarms.json` cannot be read or written, or when a fault the route has
still not been told about was queued more than 10 min ago. The command exits 0 in all those cases: a
failed unit would mail every minute, while the dead-man check mails once per change.
The body of the ping names the reason and holds no key, no title, no text, no address and no token.
The credential is read on every run that has an alarm address, also when nothing is queued, and a
missing, empty or unreadable one is a failure, not a skip: no call is made, the queue stays as it is,
and the next run reads it again. A credential that is missing or damaged on disk stops systemd before
the program runs at all (status 243), so the unit also pings fail from its stop hook.

| Answer | The message | Wait before the next try |
| --- | --- | --- |
| 200, 201 | delivered | a reminder after 4 h while the fault stays open |
| 400 | a fault is never dropped: the key owes the short "A fault was reported" instead of it, due at once, and the opening message of that key becomes it too; the same short message takes the place of a fault our own field check would not let out. A reminder or a test is dropped; an "over" is kept, because losing it would leave the key open at the route | 1 h for an "over", and 1 h for a short message the route refuses too |
| 401 | kept, and the run ends: the token is wrong for every key | 5 min, for every key |
| 409 | an "over" is the end of a key the route no longer has, so it counts as done; a reminder means the key was lost, so the fault is said again; a fault means the key is open there already | nothing |
| 429 | kept | `Retry-After` clamped to 1 s..1 h; without the header, the next sender run, at most a minute, then every 15 min from the fifth failure on |
| a redirect, 5xx, no answer, no connection | kept | the next sender run, at most a minute, then every 15 min from the fifth failure on |

A redirect is never followed, because the bearer token travels with the request. What is kept lives
in `~/.local/state/pokoin-ops/alarms.json` (0600): it also holds which faults are open, when each one
is due a reminder, when each message was queued and when it was last tried, so delete it only while
no fault is open, or those reminders go with it. All three programs rebuild the file and hold its
lock only for a disk write, never across a network call: a lock the other program still holds after
2 s ends the alarm part of that run with one logged line. The sender runs one at a time through a
lock of its own (`alarm-send.lock`, 0600) held for the whole run; a second sender that finds it
taken prints one line and does nothing, and a claim found in the file comes from a sender that died
and goes back to the front of its key at once.

### What mails and what waits

The immediate filters are opt-in. With them unset, failure mail, Secretary pushes,
healthchecks failure pings and sentinel reminders keep their existing behavior.
An invalid regex is logged and falls back to that behavior.

- `POKOIN_NOTIFY_IMMEDIATE`: regex on the full unit name. Matching units use the
  existing mail/cooldown, Secretary and healthchecks `/fail` path. Other failures
  only enter the digest with their systemd Result.
- `POKOIN_NOTIFY_BOOT_GRACE_S`: uptime grace in seconds (default 600). With the
  notify filter enabled, all failures during this grace or while the relevant system
  or user manager reports `stopping` only enter the digest, even matching units.
- `POKOIN_SENTINEL_IMMEDIATE`: regex on the check key. Only matching critical
  firing, escalation and reminder events mail; matching recoveries mail only when
  the previous alert was critical and alerted. Secretary event pushes follow the
  same selection; the full health snapshot stays unchanged. Other firing and
  escalation events enter the digest; other reminders and recoveries are dropped.
  Existing alerted state is preserved rather than replayed.
  On nezopt the live pod outages are the things that must reach the owner at once:
  `POKOIN_SENTINEL_IMMEDIATE='^pods\.(no-ready|restarted|over-memory)|^writer-run\.'`. The
  `writer-run.<container>` finding is critical too, so a writer container that is no longer its record is mailed at once.
  `install-ops-nezopt.sh alerts` adds `|^writer-run\.` to that one line of an existing
  `~/.config/pokoin/alerts.env` (inside the quotes if the value is quoted), after saving the file once as
  `alerts.env.before-writer-run` (0600); a file already naming `writer-run`, or without the variable, is left alone. To undo it,
  remove `|^writer-run\.` from that line or restore that backup. With the variable unset (or empty) every critical
  finding is mailed at once. The Failed-pod
  count, a pod whose memory could not be measured and a `kubectl` that did not answer stay
  in the digest, so the sentinel never looks like it is all clear when it did not look.
- `POKOIN_SENTINEL_IMMEDIATE_EXTRA*` and `POKOIN_NOTIFY_IMMEDIATE_EXTRA*` are the additive form of
  the two filters. Any number of variables named `<base key>_EXTRA` or `<base key>_EXTRA_<SUFFIX>`
  are read in key order and unioned into the base as `(?:base)|(?:extra1)|…`. A drop-in that needs
  one more key mailed at once sets **its own** `_EXTRA_<NAME>` and never the base key: `Environment=`
  is a process value, a process value wins over every env file (*Which server sends an alert*), so a
  drop-in naming `POKOIN_SENTINEL_IMMEDIATE` replaces the host's whole line instead of adding to it.
  That is how `pokoin-sentinel.service.d/65-marketplace.conf` on `nespc` silently disabled the
  immediate alert for `disk`, `replication`, `writer`, `container` and `expected.*` findings while it
  looked like it only added `marketplace.web`. Two guards stay in front of it: an unset or invalid base
  keeps the mail-all path and no extra can narrow it, and an extra that is not a valid regex is logged
  and dropped alone, so one broken drop-in cannot switch a working filter off.
  `deploy/ops/nezopt-user/pokoin-sentinel.service.d-60-pods-immediate.conf` and
  `…-65-marketplace.conf` are that pattern; note the doubled backslashes a unit file needs.

`pokoin-ops digest` mails deferred events grouped by key, with still-failing sentinel
keys first and counts, first/last UTC times and the latest detail. It shows at most
100 keys. Unit entries use `unit.user.<unit>` or `unit.system.<unit>` to match the
sentinel keys. The log is `digest.jsonl` (0600) in the sentinel state directory;
a successful send replaces `digest.jsonl.sent`, while a failed send keeps the log
for retry. Empty logs send nothing. `pokoin-ops digest --dry-run` prints the mail
without sending or changing files.

The alerts installers include `pokoin-digest.service` and `pokoin-digest.timer`
for the nezopt user manager and the Pi system manager. The timer runs Monday at
07:00 UTC with `Persistent=true`, catching up after downtime. No installation or
host changes happen by merging these files.

### Trade-offs to know

- **A 20–40 min `pg_dump` of `pokoin_marketplace` on a hot standby.**
  - The replay of an `AccessExclusiveLock` can cancel it after
    `max_standby_streaming_delay=30s`, for example an autovacuum truncation during the
    CardTrader nightly. The dump retries each database 3 times, 2 min apart. If every try
    fails, the sentinel's 30 h freshness check mails.
  - With `hot_standby_feedback=on`, a long dump also delays vacuum on the writer.
  - If 03:30 UTC proves flaky, move the timer to the afternoon (more API traffic, fewer
    writes).
  - The clean fix is a third, backup-only standby on mybook whose replay is paused during
    dumps. That needs a pg_hba replication entry on the Pi and is not part of this round.
- **The replica restarts once** (step P3) for `archive_mode`, which is a
  postmaster-level setting. `/healthz` returns 503 for a few seconds.
- **data_checksums stays off.** Turning it on needs `pg_checksums --enable` on a stopped
  cluster, which means writer downtime proportional to 19 GB. Not in scope. The monthly
  full read and restore are the substitute.

## 3. Verified in this branch

- `cargo test` passes every test of the crate: alert state machine, thresholds, retention,
  COPY row counter, WAL ordering, slug coverage, age + zstd round trip, the alarm answer
  table, its queue and state file, the sender's own run with its dead-man ping, and the
  fault detectors with their start, repeat, remind and end.
  `tools/pokoin-ops/tests/alarm_route.rs` drives the built binary against a stand-in route
  and stand-in commands, so nothing real is mailed, pushed, pinged or ssh'd.
- `tools/pokoin-ops/tests/e2e-backup.sh` runs against a throwaway Postgres 17.11-alpine.
  It shows that the dump refuses a primary, that the files are encrypted, that the restore
  passes with exact row counts (including quoted identifiers, newlines in values and empty
  tables), that a tampered file fails the checksum, and that no container is left behind.
- `scripts/backup/walspool-archive.test.sh` passes under GNU and under the replica image's
  own BusyBox.
- A rehearsal on nezopt with a throwaway Postgres 17.11-alpine primary and standby:
  - `ALTER SYSTEM SET archive_mode='always'` works on a standby, followed by a restart.
  - The spool archiving gave 3 segments archived, 0 failures, 0 `.ready` left.
  - The rehearsal also found that an archive script without its exec bit exits 126. That
    kills the archiver **without** incrementing `pg_stat_archiver.failed_count`. Hence
    `archive_command = 'sh …'`, and the Pi sentinel also watches the `.ready` backlog.
- `scripts/run-all-cardtrader-daily.test.sh`:
  - A full run whose dump stage fails reports every stage and exits 1.
  - A process-group SIGTERM during the catalogue stage sends the summary with
    `--exit-code 143` and `interrupted=143`, and reports no unfinished stage.
- `systemd-analyze --user verify` passes on all new units and drop-ins of that round (systemd
  255), including `OnFailure=pokoin-notify@%n.service` on a template instance. The sender units
  `pokoin-alarm-send.service` and `pokoin-alarm-send.timer` went through it later, on systemd 259,
  and it reports nothing at all about them.
- The stop hook of `pokoin-alarm-send.service` was tried on the host with the credential missing:
  the unit stops with status 243 and the hook runs, so the dead-man is told from there. A full
  run of the installed unit was not made yet (N5).
- `pokoin-ops sentinel --role nezopt --dry-run` against the live writer:
  - All database checks are OK (24 connections, standby streaming, 0 s lag, slot 0 GB).
  - It reports exactly the 3 real failed units: the 2 above plus
    `tailscale-nextcloud-setup.service`.
- Release builds come from `scripts/backup/build-pokoin-ops.sh`. The x86_64 binary
  needs glibc 2.34, so it loads on Oracle's Ubuntu 22.04 (checked in `ubuntu:22.04`). The
  aarch64 binary is for the Pi.

**Not verified end to end:** wal-g itself (`wal-push`, `backup-push` from the standby,
`pitr-test`), rclone, alert delivery from the new binary (JMAP to our own Stalwart, or Resend),
healthchecks, and the phone alarm
route (N5: a real `alarm-test` and a real sender run). These need the storage account, the
monitor and the installs below. The first real run of each step is its test, and section 5
says what to look at.

## 4. Decisions needed from Giuseppe

1. **Off-site storage.** Recommended: **Backblaze B2, EU Central**, two buckets:
   - `pokoin-pg-walg`, used by wal-g. Its key needs delete for wal-g's retention, and a
     second, read-only key serves the nezopt mirror.
   - `pokoin-pg-dumps`, with an **append-only** key (`listFiles,writeFiles`, no
     `deleteFiles`). Lifecycle rules delete `daily/` after 15 days and `weekly/` after
     57 days, so a stolen nezopt key cannot erase history.

   Estimated size is ~150 GB: about 45 GB of compressed WAL, 3 base backups at ~6 GB each,
   and 22 dump sets at ~4 GB each. That is about $1/month.

   Alternatives: Cloudflare R2 (no egress fees, but no append-only keys), or a Hetzner
   Storage Box (wal-g over SSH, rclone over SFTP).
2. **Dead-man service.** Recommended: hosted **healthchecks.io**. The free tier covers
   the 19 checks, and it keeps working when our hosts are down. A self-hosted instance
   would die with the host it watches.
3. **Dump time.** 03:30 UTC as designed, or the afternoon (see the trade-off above).
4. **Stale failed units.** Before the sentinels start, decide on the 3 failed units:
   - Fix `pokoin-site-map-refresh`, or run `systemctl --user reset-failed` on it.
   - Rerun or reset `pokoin-all-cardtrader-daily`.
   - Reset or fix `tailscale-nextcloud-setup` (system).

   Otherwise the first sentinel mail lists all three, which may be what you want.

## 5. Host changes awaiting OK (in order, each separately)

All commands run on nezopt from a checkout of this branch once it is merged (the canonical
checkout after merge, or this worktree before). Build first:

```bash
scripts/backup/build-pokoin-ops.sh
```

Each install script first checks the host's mail config, and `pokoin-ops mail-config-check` is the same proof read by
the new binary itself: the sender (`POKOIN_ALERT_MAIL_FROM`), the recipient (`POKOIN_ALERT_MAIL_TO`, or
`POKOIN_UPTIME_MAIL_TO`) and one mail transport — our own Stalwart (`POKOIN_ALERT_MAIL_JMAP_URL` with
`POKOIN_ALERT_MAIL_USER` and `POKOIN_ALERT_MAIL_PASS`, whose two credentials may also come from the
`POKOIN_UPTIME_SMTP_*` names of the same mailbox) or, with no JMAP URL set, a Resend key
(`POKOIN_UPTIME_RESEND_API_KEY` or `RESEND_API_KEY`). It reads the same env files as the mail path. If anything is
missing, empty or set to a JMAP URL that is not `https`, it names the keys and the files it looked in, prints no
value, and refuses to install. A JMAP URL that is set is never traded for a Resend key: a half-configured server
fails the check instead of mailing quietly through the provider it was meant to replace.

| # | Host | Change | Command | Restarts | Check after |
| --- | --- | --- | --- | --- | --- |
| N1 | nezopt (writer) | `max_slot_wal_keep_size = 50GB` via ALTER SYSTEM + reload | `scripts/backup/install-ops-nezopt.sh slot-cap` | none | prints `50GB`; slot `wal_status` stays `reserved` |
| N2 | nezopt (user) | `~/.local/bin/pokoin-ops`; `pokoin-notify@`; OnFailure and dead-man drop-ins on cardtrader-daily, site-map-refresh, overflow-sync, shipping-rates-sync, uptime-mail; `pokoin-sentinel.timer` | `scripts/backup/install-ops-nezopt.sh alerts` | none (drop-ins apply on the next run) | `systemctl --user start pokoin-notify@pokoin-site-map-refresh.service.service` sends one real failure mail |
| P1 | Pi | `/usr/local/bin/pokoin-ops`; `/etc/pokoin/alerts.env` (Resend key copied from nezopt); `pokoin-notify@`; drop-ins on `pokoin-rust-job@` and `pokoin-pi-watchdog`; `pokoin-sentinel.timer` | `scripts/backup/install-ops-pi.sh alerts` | none | dry-run output printed by the script; `journalctl -u pokoin-sentinel` |
| O1 | Oracle `pokoin-marketplace` | `/usr/local/bin/pokoin-ops`; `/etc/pokoin/alerts.env`; `pokoin-notify@`; drop-in on `pokoin-cardtrader-daily-market-refresh` | `scripts/backup/install-ops-oracle.sh` | none | `systemctl show … -p OnFailure` printed by the script |
| H1 | healthchecks.io | create the project; put the ping key in `POKOIN_HC_PING_KEY` on all three hosts (`~/.config/pokoin/alerts.env`, `/etc/pokoin/alerts.env`) | `POKOIN_HC_API_KEY=… ~/.local/bin/pokoin-ops hc-provision` | none | 19 checks listed; all green after one day, except `nezopt-alarm-send`, which stays new, without a colour and without a mail, until the first ping after N5 |
| S1 | B2 (or the chosen store) | buckets, keys and lifecycle rules as in section 4.1 | provider console; rclone remotes `pokoin-dumps` and `pokoin-walg-ro` in `~/.config/rclone/rclone.conf` on nezopt; rclone binary in `~/.local/bin` | none | `rclone lsd pokoin-dumps:` |
| N3 | nezopt (user) | `~/.config/pokoin/backup.env`; age key pair (`backup keygen`, **copy `~/.config/pokoin/backup-age.key` offline**); `pokoin-pgdump.timer` | `scripts/backup/install-ops-nezopt.sh backups` then `systemctl --user start pokoin-pgdump.service` | none | `journalctl --user -u pokoin-pgdump`: 27 files; `rclone ls pokoin-dumps:pokoin-pg-dumps/daily` |
| P2 | Pi | wal-g binary (pinned sha256), `/etc/pokoin/walg.env` (libsodium key from `openssl rand -hex 32`, **copy it offline**; PGPASSWORD of `pokoin_marketplace`), spool dirs, archive script, `pokoin-wal-push.timer`, `pokoin-basebackup.timer` | `scripts/backup/install-ops-pi.sh walg ./wal-g-pg-<ver>-aarch64 <sha256>` | none | the script runs `wal-g backup-list` against the bucket |
| P3 | Pi replica | `ALTER SYSTEM SET archive_mode='always'`, `archive_command='sh …/walspool-archive.sh %p %f'`; one container restart (watchdog paused around it); then the first base backup | `scripts/backup/install-ops-pi.sh archiving --restart-replica` at a quiet hour | **replica container**, a few seconds of 503 | `pg_stat_archiver` counts up; spool drains within a minute; `wal-g backup-list` shows the first backup |
| N4 | nezopt (user) | wal-g x86_64 in `~/.local/bin`; `~/.config/pokoin/walg-mirror.env`; enable mirror + monthly restore tests | rerun `scripts/backup/install-ops-nezopt.sh backups` | none | `systemctl --user start pokoin-backup-mirror.service pokoin-restore-test.service`; both send a mail |
| N5 | nezopt (user) | the phone alarm: `POKOIN_OPS_ALARM_URL` and `POKOIN_PI_SSH` in `~/.config/pokoin/alerts.env`, the monitor's alarm token as the encrypted credential `~/.config/pokoin/monitor.token.cred`, and the sender `pokoin-alarm-send.service` with `pokoin-alarm-send.timer` (the installer enables that timer only when the encrypted file is already there) | no installer writes the two settings or the credential yet: put the encrypted file there by hand (0600; the repository never holds or makes it), then run `scripts/backup/install-ops-nezopt.sh alerts` for the new program, the sender unit and its timer (the timer is enabled only because the file is there; with no address nothing is sent or pinged), then add the two settings to `alerts.env`, then at once `systemd-run --user --wait --pipe --collect -p LoadCredentialEncrypted=monitor.token:$HOME/.config/pokoin/monitor.token.cred $HOME/.local/bin/pokoin-ops alarm-test` | none | `alarm-test` exits 0 and the phone shows the test alarm; run without a credential it exits non-zero with one line naming `monitor.token`; `systemctl --user start pokoin-alarm-send.service` exits 0; after `systemctl --user start pokoin-pi-health.service pokoin-sentinel.service`, `journalctl --user -u pokoin-pi-health -n 20` has no `alarm:` line, and `~/.local/state/pokoin-ops/alarms.json` holds no pending message |
| N6 | nezopt (user) | `pokoin-lan-containers.service` with `pokoin-lan-containers.timer`: the two containers that publish a port on the LAN address `192.168.178.47` are started once that address is on a link, and only where Docker recorded the bind fault for them | `scripts/backup/install-ops-nezopt.sh lan-containers` | none | `systemctl --user list-timers pokoin-lan-containers.timer` shows the timer; `systemctl --user start pokoin-lan-containers.service` exits 0, prints `started <name>` for what it took up and `left stopped <name> (<reason>)` for what it left be, and prints nothing while both containers run |

The installers never print secrets. Their only key copy is the Resend key, from nezopt's
`uptime-mail.env` into a root-only env file on the Pi and on Oracle. That `alerts.env` also
holds the recipient (`POKOIN_ALERT_MAIL_TO`) and sender (`POKOIN_ALERT_MAIL_FROM`) of alert
mail, which come only from configuration. A newly created file lists both keys empty for the
owner to fill in; the installer refuses until they are set. No installer copies or writes the
Stalwart settings: `POKOIN_ALERT_MAIL_JMAP_URL` and its two credential keys go into those same
env files by hand, and until a host has them its alert mail still leaves through Resend. The alarm credential of N5 is put in
place by hand (0600), and no installer nor the repository ever makes, reads or prints it: its one
line is read at the moment of sending and appears in no log, error, argument, queue file or mail.
The order of N5 matters: first the encrypted file, then the installer's `alerts` step, then the two
settings, then at once `alarm-test`. With the address set and the file missing, every check with a
new fault would start a unit that fails.

To undo N5, disable and stop `pokoin-alarm-send.timer`, remove its two lines from
`~/.config/pokoin/alerts.env`, and delete `~/.config/pokoin/monitor.token.cred` (the sender does
nothing without an address, but its timer would keep starting it every minute). With no alarm
address the two checks and the sender do nothing at all for the alarms - no probe, no ask, no state
file, no stamp, no ping - and mail, Secretary pushes and healthchecks pings keep their behaviour.
`alarms.json`, `alarms.lock` and `alarm-send.lock` in `~/.local/state/pokoin-ops` may be deleted
while no fault is open; the file also holds which faults are open, when each one is due a reminder,
when each message was queued and when it was last tried, so deleting it during a fault loses that
fault's reminders. All three programs rebuild the queue file.

## 6. Restoring

From a dump set (any machine with docker; the age identity is needed):

```bash
pokoin-ops backup decrypt /home/nez/mnt/mybook/pokoin-backups/dumps/<stamp>/pokoin_marketplace.dump.zst.age | zstd -d > pokoin_marketplace.dump
```

```bash
pg_restore -d postgres -C -j 4 pokoin_marketplace.dump
```

Globals (roles) come first: decrypt `globals.sql.zst.age` the same way, then run it with
`psql -f`.

Point in time (wal-g, from the bucket or from the mybook mirror with
`WALG_FILE_PREFIX`):

1. `wal-g backup-fetch <empty dir> LATEST` (or a backup name from `wal-g backup-list`).
2. Remove `standby.signal` and add to `postgresql.auto.conf`:
   - `restore_command = 'wal-g wal-fetch %f %p'`
   - `recovery_target_time = '<UTC time>'`
   - `recovery_target_action = 'promote'`
   - `primary_conninfo = ''`
   - `archive_mode = 'off'`
3. Touch `recovery.signal` and start Postgres 17.

`backup pitr-test` does exactly this every month. Read `tools/pokoin-ops/src/backup/pitr.rs`
for the container details: the same Alpine image as the replica, so collations match, and
WAL pre-fetched on the host.
