# Automatic deploy of the Rust API

**Built switched off. Nothing deploys automatically until the owner enables the units.**

`scripts/auto-deploy-rust.sh` deploys `origin/main` when it changed: the API on the nezopt overflow, the website, and the
nightly CardTrader job. It runs the steps of [RUST_RUNTIME.md](RUST_RUNTIME.md#deploy) in order and checks the result. It is
the same shape as LucinaOS's `auto-public-sync`: it watches `main`, coalesces to the newest tip, holds a lock, records one
state per sha, never retries a failed sha by itself, and can be paused with a file.

## Target

`POKOIN_DEPLOY_TARGET` says what a run deploys. Two values; anything else exits 2 with a message.

| Value | Deploys | Its baseline and its verification come from |
| --- | --- | --- |
| `overflow` | the `nespc` k3s overflow (formerly `nezopt`) alone, with `scripts/nezopt-k3s.sh release <sha>`. Neither the Pi's installer `scripts/deploy-pokoin-rust.sh` nor `scripts/nezopt-k3s.sh sync` is called | `scripts/nezopt-k3s.sh status` — its `rust release: releases/<sha12>` line, read back as a full sha — and `HEALTH_URL` answering 200 |
| `pi+overflow` (the default) | the Pi first, then the overflow | the Pi: the `x-pokoin-release` header on `HEALTH_URL`, plus the overflow release line |

The service unit sets `POKOIN_DEPLOY_TARGET=overflow`, because the Pi is out of service and the overflow alone is
production. When the Pi serves traffic again, change that line to `pi+overflow` (or delete it: that is the default) and run
`scripts/install-auto-deploy-rust.sh` again, so the installed unit carries the change.

`release <sha>` is used instead of `sync` because `sync` follows the Pi: it reads the Pi's current release and rebuilds the
pods' settings secret from the Pi's env file, and its systemd unit on nezopt is blocked on purpose
([NEZOPT_OVERFLOW.md](NEZOPT_OVERFLOW.md)). Calling it from here would go around that block. `release <sha>` touches the
release only — build when it is missing, switch `current`, prune, restart the pods — and nothing else: no env secret, no
sitemaps, no manifest. A run with `pi+overflow` keeps `sync` exactly as before.

## Flow

One run does four steps, in this order. `log/results.log` gets one line per step result.

1. Look at `~/scratch/pokoin-auto-deploy/pause` (the state dir is `$POKOIN_AUTODEPLOY_DIR`). If it exists, print why and exit 0.
2. Take the lock (`flock -n`). A second run says "another run is going" and exits 0.
3. `git fetch origin`; the tip is `origin/main`.
4. Baseline: the newer of the last `done` sha and the release the target serves (see "Target"). A deploy by hand therefore
   moves the baseline.
5. Skip the API step when the tip is already `done` or `failed`, or when nothing under `pokoin-rust/` or
   `deploy/systemd/pokoin-rust-api.service` changed since the baseline. The website and the nightly job are still looked at:
   they have baselines of their own.
6. Migration guard (below).
7. **API**: state `started`, then `scripts/build-pokoin-rust-release.sh <sha>` (tests plus aarch64 build). With the `overflow`
   target that is followed by `scripts/nezopt-k3s.sh release <sha>` from `~/pokoin-deploy/rust-release`, which activates that
   commit there. With `pi+overflow` it is `scripts/deploy-pokoin-rust.sh` from the same checkout (the installer checks health
   and restores the previous binary itself), then `scripts/nezopt-k3s.sh sync`. Either way the step ends with the check of
   "Target".
8. **Settings**: the deployment's `PKN_*` values are read before the API step and again after it (`scripts/nezopt-k3s.sh env`,
   read-only). A deploy must never move them. A difference is `failed settings` and the run stops there: the website and the
   job get nothing.
9. **Website**: when the files the website build reads changed since the sha of the last promoted version, run
   `scripts/publish-web.sh <sha>`, read the version id and its preview URL back from its output — the **first** ones it
   prints, which are the final version's, since the same run then uploads that build's files version too
   (`WEB_HOST.md`, "The two steps") — and ask the preview for `/`
   and for `/marketplace`. Only when both answer 200 with HTML: `scripts/publish-web.sh --promote <id>`, then check
   `WEB_LIVE_URL` answers 200. That promote deploys the files version, waits about a minute for the new chunks to answer
   from the live site, and only then gives the version traffic, so the step is slower than one deploy by design; a
   promote that stops in the middle leaves the files version live and counts as `failed website`, never as a silent pass.
   A failed preview is never promoted, so a bad build never gets traffic.
10. **Nightly job**: when `scripts/run-all-cardtrader-daily.sh`, or one of the `scripts/` files it sources or calls, changed
    since the checkout in `~/pokoin-deploy/cardtrader-daily` last moved, run `scripts/deploy-cardtrader-daily-checkout.sh <sha>`
    — but only when that job's own lock file is free. If the job is running, the step is `skipped job` with that reason: this
    run never queues behind the nightly job, and the next trigger moves the checkout.
11. All good: `done`. A failing step: `failed <step>`. If a commit landed meanwhile, look at `main` once more (one extra round).

`--dry-run` prints the range, the changed paths, the decision, the reason and what each of the four steps would run, and runs
nothing (it does not fetch). `--status` prints the last 10 state lines and whether `pause` exists.

## States

State file: `<state dir>/state`, lines `<sha> <state> [reason]`; the last line per sha counts. Logs: `<state dir>/log/<sha>.log`,
one summary line per result in `log/results.log`.

| State | Meaning | Next |
| --- | --- | --- |
| `started` | A run is going, or one died mid-way | the next trigger deploys it again |
| `done` | The API is live on the target and verified; the settings did not move; the website and the nightly job went out, or needed nothing | nothing |
| `failed <step>` | `build`, `deploy`, `sync`, `release`, `verify`, `settings`, `web-upload`, `web-preview`, `web-promote`, `web-verify`, `job`, `migration-pending` or `no-baseline` | never retried; the next `main` commit starts afresh |
| `skipped` | Nothing under `pokoin-rust/` changed; the website and the nightly job were still looked at | the next commit is looked at |
| `stalled` | The build refused to start (under 60 GB free), or the owner acked migrations | retried on the next trigger |

The last word of a `failed` line names the step, and `log/results.log` has one line per step result:
`<sha> done api`, `done settings`, `done web` or `skipped web`, `done job` or `skipped job`, `failed <step>`.

Exit codes: 0 done, skipped, paused, stalled or busy; 1 a step failed; 2 cannot plan (fetch failed, no baseline); 3
migration-pending. A non-zero exit fails the unit, and the user-wide `service.d/90-alert.conf` (`OnFailure=pokoin-notify@%n`,
`pokoin-ops notify-unit`) mails the owner and pushes to Secretary, once per failed sha. `pokoin-ops` has no call that records a
success, so `done` goes to the log only.

## Settings of the four steps

The defaults are scripts of the commit being deployed, run from `DEPLOY_CWD` (`~/pokoin-deploy/rust-release`). Override any of
them to try a run without touching production; the tests do exactly that.

| Env | Default | What it is |
| --- | --- | --- |
| `POKOIN_DEPLOY_TARGET` | `pi+overflow`; the unit sets `overflow` | the target of the run (see "Target") |
| `RELEASE_CMD` | `scripts/nezopt-k3s.sh release` | what the `overflow` target runs in place of `DEPLOY_CMD` and `SYNC_CMD`, with the sha: it activates that commit on the overflow and never reads the Pi |
| `ENV_CMD` | `scripts/nezopt-k3s.sh env` | the settings guard. Read-only: prints the deployment's `PKN_*` values as `NAME=value` lines, nothing else |
| `WEB_CMD` | `scripts/publish-web.sh` | the website step. `<sha>` uploads a version; `--promote <id>` gives it traffic |
| `POKOIN_WEB_VERSIONS_LOG` | `~/pokoin-deploy/web-versions.tsv` | the website baseline: the newest row whose state is `promoted`, and the sha it published |
| `WEB_LIVE_URL` | `https://pokoin.com` | asked after the promote |
| `JOB_CMD` | `scripts/deploy-cardtrader-daily-checkout.sh` | the nightly-job step, run with the sha |
| `JOB_DIR` | `~/pokoin-deploy/cardtrader-daily` | the job's own checkout; its `HEAD` is the job's baseline |
| `POKOIN_CT_DAILY_LOCK` | `$HOME/data/pokoin-catalog-refresh/daily.lock` | the lock `JOB_CMD` waits on and the nightly unit's `ExecStart` holds: when it is held, the step is `skipped job`, never waited for |

A step whose baseline cannot be read is skipped, not failed: no readable `promoted` sha in the versions log means no website
call, and a `JOB_DIR` that holds no known commit means no job call — as does a nightly job that is running. The run still says
`done`, and the next run acts once the baseline is readable or the job is through. Read `<state dir>/log/<sha>.log` to see
which step was skipped and why.

## Migration guard

If any file under `scripts/sql/` was added or changed between the baseline and the tip, nothing is deployed: state
`failed migration-pending`, the files are listed in the log, exit 3. Migrations are applied by hand on the writer and must precede
the API that needs them. Then either deploy by hand (the target then serves it, so the baseline moves), or
`scripts/auto-deploy-rust.sh --ack-migrations <sha>` after applying them. The ack allows only that exact sha; the next commit
with a migration is blocked again.

## Pause

```bash
echo "why" > ~/scratch/pokoin-auto-deploy/pause     # stops every trigger
rm ~/scratch/pokoin-auto-deploy/pause               # resumes
```

Pause before a manual deploy, a risky merge, or a website publish you want to do by hand. A run already in progress finishes.
While the file exists none of the four steps runs, and no state is written.

## Install, enable, pause, uninstall (the owner runs these)

Nothing is installed by the repo. The units hold no absolute path: the service runs an installed copy of the script,
`ExecStart=%h/.local/bin/pokoin-auto-deploy-rust`, with `POKOIN_AUTODEPLOY_REPO=%h/pokoin-deploy/auto-deploy-repo`. The reason
for the copy: the build script checks out commits in `~/pokoin-deploy/rust-release`, and a bash script must not execute from a
file its own run replaces. The planning repo is a dedicated clone used to fetch and to diff paths between commits; the build
never switches it. (The script moves its checkout to the tip right before the build so the tip's own build script runs. The
build and deploy then work in `~/pokoin-deploy/rust-release`, so deploy, sync, release and the rest run the scripts of the
commit being deployed.)
The script never creates the planning repo: if it is missing it exits 2 and prints the `git clone` command.

```bash
scripts/install-auto-deploy-rust.sh            # script to ~/.local/bin, clone the planning repo if missing, units to
                                               # ~/.config/systemd/user/, daemon-reload, and create the pause file
pokoin-auto-deploy-rust --dry-run              # read the plan first (needs POKOIN_AUTODEPLOY_REPO=~/pokoin-deploy/auto-deploy-repo)
rm ~/scratch/pokoin-auto-deploy/pause          # a fresh install is paused until you remove this file
systemctl --user enable --now pokoin-rust-auto-deploy.timer    # printed by the installer, never run by it
```

Enabling it is those two moves and nothing else: remove the pause file, then start the timer. The installer never enables the
timer and never removes the pause file, and it copies the units as they are in the repo — including
`Environment=POKOIN_DEPLOY_TARGET=overflow`, which is what keeps the Pi out of every run (see "Target").

`--no-pause` installs without creating the pause file. Pause again with `echo why > ~/scratch/pokoin-auto-deploy/pause`.
Switch off: `systemctl --user disable --now pokoin-rust-auto-deploy.timer`. Remove everything:
`scripts/install-auto-deploy-rust.sh --uninstall` (disables the timer, removes the units and the installed script; keeps the
planning clone, the state dir and the pause file).

The `.timer` (every 15 minutes) is the only trigger. There is no `.path` unit: nothing fetches `origin/main` on its own, so a
path unit on the remote-tracking ref would never fire reliably. The script does the fetch. After a script change, run the
installer again to refresh the installed copy.

## Roll back

A failed install restores itself. For anything else follow [RUST_RUNTIME.md](RUST_RUNTIME.md#rollback): point
`/srv/pokoin/rust/current` at `previous` and restart `pokoin-rust-api`. Then `touch` the pause file so the automation does not
redeploy the bad sha's successor before you have looked.

## Test

`bash scripts/auto-deploy-rust.test.sh` runs the script against a throwaway repo with fake build, deploy, sync, release,
status, settings, website and nightly-job commands, a fake `curl` on `PATH`, and from a path outside any git repo. No network,
and nothing under `$HOME` or the nightly job's real lock file: both are pointed into the temp dir. It covers both targets, each
failing step, "never promote after a failed preview", that a held nightly-job lock skips the step instead of waiting for it, and
that a pause runs nothing.

`bash scripts/nezopt-k3s.test.sh` covers the `release <sha>` subcommand alone: fake `docker`, `kubectl`, `ssh`, `rsync`,
`systemctl` and `cargo` on `PATH`, the release binaries already present so nothing is built, an overflow home and a repository
in a temp dir. It checks that a sha which is not a full commit of that repo is refused before anything is touched, that the
`current` link moves and the old releases are pruned, that only the two `rollout restart`s reach the cluster, and that the Pi is
never contacted.
