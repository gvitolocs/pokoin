#!/usr/bin/env bash
# Encrypted host-configuration snapshot for Pokoin fleet hosts (nespc, pi-home, nezopt).
# Streams tar | zstd | pokoin-ops backup encrypt so no unencrypted archive ever touches disk.
set -euo pipefail
umask 077

usage() {
  cat <<'USAGE'
Usage: host-config-backup.sh --host <name> [options]

Options:
  --host <name>            Logical host name (nespc, pi-home, nezopt, or custom)
  --out-dir <dir>          Base output directory (stores under <dir>/<host>/)
  --ssh-host <ssh-target>  Pull config from a remote host over SSH instead of local
  --recipients <file>      age recipients file (default: $POKOIN_BACKUP_AGE_RECIPIENTS_FILE or ~/.config/pokoin/backup-age.pub)
  --identity <file>        age identity key for round-trip verify if present (default: ~/.config/pokoin/backup-age.key)
  --pokoin-ops <bin>       Path to pokoin-ops binary (default: auto-detected)
  --rclone-remote <remote> Upload host dir via rclone (e.g. oracle-backups:/home/ubuntu/host-config-backups)
  --scp-remote <host:dir>  Upload archive via scp/ssh (e.g. oracle-peer1:/home/ubuntu/host-config-backups)
  --require-mount <path>   Abort unless <path> is a mounted filesystem
  --keep-daily <n>         Daily snapshots to keep locally/remotely (default: 14)
  --keep-weekly <n>        Sunday weekly snapshots to keep (default: 4)
  --extra-path <path>      Additional local path to include (repeatable)
  --no-default-paths       Do not collect built-in host paths (for tests)
  -h, --help               Show this help
USAGE
}

die() { echo "host-config-backup: $*" >&2; exit 1; }

HOST_NAME=""
OUT_DIR=""
SSH_HOST=""
RECIPIENTS="${POKOIN_BACKUP_AGE_RECIPIENTS_FILE:-$HOME/.config/pokoin/backup-age.pub}"
IDENTITY="${POKOIN_BACKUP_AGE_IDENTITY:-$HOME/.config/pokoin/backup-age.key}"
POKOIN_OPS="${POKOIN_OPS_BIN:-}"
RCLONE_REMOTE=""
SCP_REMOTE=""
REQUIRE_MOUNT=""
KEEP_DAILY=14
KEEP_WEEKLY=4
NO_DEFAULT_PATHS=0
EXTRA_PATHS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) HOST_NAME="${2:-}"; shift 2 ;;
    --out-dir) OUT_DIR="${2:-}"; shift 2 ;;
    --ssh-host) SSH_HOST="${2:-}"; shift 2 ;;
    --recipients) RECIPIENTS="${2:-}"; shift 2 ;;
    --identity) IDENTITY="${2:-}"; shift 2 ;;
    --pokoin-ops) POKOIN_OPS="${2:-}"; shift 2 ;;
    --rclone-remote) RCLONE_REMOTE="${2:-}"; shift 2 ;;
    --scp-remote) SCP_REMOTE="${2:-}"; shift 2 ;;
    --require-mount) REQUIRE_MOUNT="${2:-}"; shift 2 ;;
    --keep-daily) KEEP_DAILY="${2:-}"; shift 2 ;;
    --keep-weekly) KEEP_WEEKLY="${2:-}"; shift 2 ;;
    --extra-path) EXTRA_PATHS+=("${2:-}"); shift 2 ;;
    --no-default-paths) NO_DEFAULT_PATHS=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
done

[[ -n "$HOST_NAME" ]] || die "--host is required"
[[ "$HOST_NAME" =~ ^[A-Za-z0-9._-]+$ ]] || die "invalid --host: $HOST_NAME"
[[ -n "$OUT_DIR" ]] || OUT_DIR="$HOME/data/host-config-backups"
[[ -f "$RECIPIENTS" ]] || die "recipients file not found: $RECIPIENTS"

if [[ -z "$POKOIN_OPS" ]]; then
  if [[ -x "$HOME/.local/bin/pokoin-ops" ]]; then
    POKOIN_OPS="$HOME/.local/bin/pokoin-ops"
  elif command -v pokoin-ops >/dev/null 2>&1; then
    POKOIN_OPS="$(command -v pokoin-ops)"
  else
    die "pokoin-ops binary not found (pass --pokoin-ops)"
  fi
fi

if [[ -n "$REQUIRE_MOUNT" ]]; then
  mountpoint -q "$REQUIRE_MOUNT" || die "$REQUIRE_MOUNT is not mounted; refusing to write backups"
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/pokoin-host-backup.XXXXXX")"
chmod 0700 "$STAGE"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
DOW="$(date -u +%u)" # 7 = Sunday
DEST_DIR="$OUT_DIR/$HOST_NAME"
mkdir -p "$DEST_DIR"
chmod 0700 "$DEST_DIR"
OUT_FILE="$DEST_DIR/host-config-${HOST_NAME}-${STAMP}.tar.zst.age"

mkdir -p "$STAGE/files" "$STAGE/meta"

copy_local_path() {
  local src="$1"
  [[ -e "$src" ]] || return 0
  local rel="${src#/}"
  local parent
  parent="$(dirname "$rel")"
  mkdir -p "$STAGE/files/$parent"
  tar -C / \
    --exclude='*/backup-age.key' \
    --exclude='*.sock' \
    --exclude='S.*' \
    --exclude='agent.*' \
    --exclude='*.bak-*' \
    --warning=no-file-ignored \
    -cf - "$rel" 2>/dev/null | tar -C "$STAGE/files" -xf - || true
}

collect_local_nespc() {
  copy_local_path "$HOME/.config/pokoin"
  copy_local_path "$HOME/.config/systemd/user"
  copy_local_path "$HOME/.config/rclone/rclone.conf"
  copy_local_path "$HOME/.ssh"
  copy_local_path "/etc/systemd/system/cloudflared-harness.service"
  copy_local_path "/etc/cloudflared"

  systemctl --user list-unit-files --state=enabled --no-legend 2>/dev/null > "$STAGE/meta/systemd-enabled-user.txt" || true
  systemctl list-unit-files --state=enabled --no-legend 2>/dev/null > "$STAGE/meta/systemd-enabled-system.txt" || true
  crontab -l 2>/dev/null > "$STAGE/meta/crontab.txt" || true
  apt-mark showmanual 2>/dev/null | sort > "$STAGE/meta/packages-manual.txt" || true
  ip -br addr 2>/dev/null > "$STAGE/meta/ip-addr.txt" || true
  if command -v docker >/dev/null 2>&1; then
    docker ps -a --format '{{.Names}}\t{{.Image}}\t{{.Status}}' 2>/dev/null > "$STAGE/meta/docker-ps.txt" || true
    local ids
    ids="$(docker ps -aq 2>/dev/null || true)"
    if [[ -n "$ids" ]]; then
      # shellcheck disable=SC2086
      docker inspect $ids 2>/dev/null > "$STAGE/meta/docker-containers.json" || true
    fi
  fi
}

collect_local_nezopt() {
  copy_local_path "$HOME/.config/pokoin"
  copy_local_path "$HOME/secrets/pokoin-pg-ca"
  copy_local_path "$HOME/.config/systemd/user"
  copy_local_path "$HOME/.ssh/config"
  copy_local_path "$HOME/.ssh/authorized_keys"

  systemctl --user list-unit-files --state=enabled --no-legend 2>/dev/null > "$STAGE/meta/systemd-enabled-user.txt" || true
  ip -br addr 2>/dev/null > "$STAGE/meta/ip-addr.txt" || true
}

collect_remote_pi() {
  local target="$1"
  ssh -n -o BatchMode=yes -o ConnectTimeout=15 "$target" 'bash -s' <<'REMOTE' | tar -C "$STAGE" -xf -
set -euo pipefail
umask 077
tmp="$(mktemp -d -t pokoin-pi-cfg.XXXXXX)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/files" "$tmp/meta"

copy_if() {
  local p="$1"
  [[ -e "$p" ]] || return 0
  local rel="${p#/}"
  tar -C / \
    --exclude='*/backup-age.key' \
    --exclude='*.sock' \
    --exclude='S.*' \
    --exclude='agent.*' \
    --exclude='*.bak-*' \
    --warning=no-file-ignored \
    -cf - "$rel" 2>/dev/null | tar -C "$tmp/files" -xf - || true
}

copy_if /etc/pokoin
copy_if /etc/cloudflared
copy_if /etc/fstab
copy_if /srv/pokoin/postgres/pgdata/pg_hba.conf
copy_if /srv/pokoin/postgres/pgdata/postgresql.conf
copy_if /srv/pokoin/postgres/pgdata/postgresql.auto.conf
copy_if /root/.ssh
for u in /home/*/.ssh; do
  [[ -d "$u" ]] && copy_if "$u"
done
for f in /etc/systemd/system/pokoin* /etc/systemd/system/cloudflared*; do
  [[ -e "$f" ]] && copy_if "$f"
done

systemctl list-unit-files --state=enabled --no-legend 2>/dev/null > "$tmp/meta/systemd-enabled-system.txt" || true
apt-mark showmanual 2>/dev/null | sort > "$tmp/meta/packages-manual.txt" || true
ip -br addr 2>/dev/null > "$tmp/meta/ip-addr.txt" || true
if command -v docker >/dev/null 2>&1; then
  docker ps -a --format '{{.Names}}\t{{.Image}}\t{{.Status}}' 2>/dev/null > "$tmp/meta/docker-ps.txt" || true
  ids="$(docker ps -aq 2>/dev/null || true)"
  if [[ -n "$ids" ]]; then
    docker inspect $ids 2>/dev/null > "$tmp/meta/docker-containers.json" || true
  fi
fi

tar -C "$tmp" -cf - files meta
REMOTE
}

if [[ "$NO_DEFAULT_PATHS" -eq 0 ]]; then
  if [[ -n "$SSH_HOST" ]]; then
    case "$HOST_NAME" in
      pi-home) collect_remote_pi "$SSH_HOST" ;;
      *) die "remote SSH collection currently supports --host pi-home (got: $HOST_NAME)" ;;
    esac
  else
    case "$HOST_NAME" in
      nespc) collect_local_nespc ;;
      nezopt) collect_local_nezopt ;;
      pi-home)
        copy_local_path /etc/pokoin
        copy_local_path /etc/cloudflared
        copy_local_path /etc/fstab
        copy_local_path /srv/pokoin/postgres/pgdata/pg_hba.conf
        copy_local_path /srv/pokoin/postgres/pgdata/postgresql.conf
        copy_local_path /srv/pokoin/postgres/pgdata/postgresql.auto.conf
        for f in /etc/systemd/system/pokoin* /etc/systemd/system/cloudflared*; do
          [[ -e "$f" ]] && copy_local_path "$f"
        done
        systemctl list-unit-files --state=enabled --no-legend 2>/dev/null > "$STAGE/meta/systemd-enabled-system.txt" || true
        ;;
      *) ;;
    esac
  fi
fi

for p in "${EXTRA_PATHS[@]}"; do
  copy_local_path "$p"
done

FILE_COUNT="$(find "$STAGE/files" -type f 2>/dev/null | wc -l | tr -d ' ')"
OPS_VER="$("$POKOIN_OPS" --version 2>/dev/null || echo unknown)"
cat > "$STAGE/MANIFEST.json" <<JSON
{
  "host": "$HOST_NAME",
  "timestamp_utc": "$STAMP",
  "day_of_week": $DOW,
  "source": "${SSH_HOST:-local}",
  "file_count": $FILE_COUNT,
  "pokoin_ops": "$OPS_VER"
}
JSON

# Stream directly: tar -> zstd -> pokoin-ops backup encrypt (zero plaintext tarball on disk)
tar -C "$STAGE" -cf - . \
  | zstd -q -6 -T0 \
  | "$POKOIN_OPS" backup encrypt --recipients "$RECIPIENTS" --out "$OUT_FILE" --sha256

# Verify sha256 sidecar matches ciphertext
( cd "$DEST_DIR" && sha256sum -c "$(basename "$OUT_FILE").sha256" >/dev/null )

# Full round-trip decrypt verification when identity key is present locally
if [[ -f "$IDENTITY" ]]; then
  VERIFY_LIST=""
  if ! VERIFY_LIST="$(POKOIN_BACKUP_AGE_IDENTITY="$IDENTITY" "$POKOIN_OPS" backup decrypt "$OUT_FILE" | zstd -q -d | tar -tf -)" \
      || ! printf '%s\n' "$VERIFY_LIST" | grep -qx './MANIFEST.json'; then
    rm -f "$OUT_FILE" "${OUT_FILE}.sha256"
    die "round-trip decrypt verification failed for $OUT_FILE"
  fi
fi

# Retention pruning: keep newest KEEP_DAILY snapshots + newest KEEP_WEEKLY Sunday snapshots
prune_dir() {
  local dir="$1"
  mapfile -t files < <(find "$dir" -maxdepth 1 -type f -name "host-config-${HOST_NAME}-*.tar.zst.age" | sort -r)
  local keep_list=()
  local i=0
  local weekly=0
  for f in "${files[@]}"; do
    local keep=0
    if (( i < KEEP_DAILY )); then
      keep=1
    else
      local base stamp ymd dow
      base="$(basename "$f")"
      stamp="${base#host-config-"${HOST_NAME}"-}"
      stamp="${stamp%.tar.zst.age}"
      ymd="${stamp%%T*}"
      if [[ "$ymd" =~ ^[0-9]{8}$ ]]; then
        dow="$(date -u -d "${ymd:0:4}-${ymd:4:2}-${ymd:6:2}" +%u 2>/dev/null || echo 0)"
        if [[ "$dow" == "7" ]] && (( weekly < KEEP_WEEKLY )); then
          keep=1
          weekly=$((weekly + 1))
        fi
      fi
    fi
    if (( keep == 1 )); then
      keep_list+=("$f")
    else
      rm -f "$f" "${f}.sha256"
    fi
    i=$((i + 1))
  done
  echo "${#keep_list[@]}"
}

KEPT="$(prune_dir "$DEST_DIR")"

# Off-site upload (rclone or scp)
if [[ -n "$RCLONE_REMOTE" ]]; then
  rclone sync "$DEST_DIR" "${RCLONE_REMOTE%/}/$HOST_NAME" --transfers 2
fi
if [[ -n "$SCP_REMOTE" ]]; then
  remote_host="${SCP_REMOTE%%:*}"
  remote_base="${SCP_REMOTE#*:}"
  ssh -n -o BatchMode=yes "$remote_host" "mkdir -p '${remote_base%/}/$HOST_NAME' && chmod 700 '${remote_base%/}/$HOST_NAME'"
  scp -q "$OUT_FILE" "${OUT_FILE}.sha256" "${remote_host}:${remote_base%/}/${HOST_NAME}/"
fi

SIZE_KB=$(( ( $(stat -c%s "$OUT_FILE") + 1023 ) / 1024 ))
echo "host-config-backup: $HOST_NAME -> $(basename "$OUT_FILE") (${SIZE_KB} KB, ${FILE_COUNT} files, ${KEPT} kept)"
