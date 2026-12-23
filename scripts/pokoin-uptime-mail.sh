#!/bin/bash
# Probe public /healthz from nezopt (not the Pi). Mail Giuseppe on down/up.
# Pi cannot send this mail if the box itself is dead.
# Transport order: our own Stalwart submission (POKOIN_UPTIME_SMTP_HOST), then Resend, then
# sendmail, then a direct MX delivery. With a host set, nothing else is ever tried.
set -u

# The env files first, and never over a value the environment already holds: a systemd
# Environment= line wins over the file, exactly as in pokoin-ops (src/env.rs). Same order as
# there, so the first file that defines a key decides it. ENV_FILE adds one more, last.
load_env_file() { # <path>
  local path="$1" line key value
  [ -r "$path" ] || return 0
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%$'\r'}"
    line="${line#"${line%%[![:space:]]*}"}"
    case "$line" in '' | '#'*) continue ;; esac
    line="${line#export }"
    key="${line%%=*}"
    [ "$key" = "$line" ] && continue
    case "$key" in '' | *[!A-Za-z0-9_]*) continue ;; esac
    [ -n "${!key:-}" ] && continue
    value="${line#*=}"
    value="${value#"${value%%[![:space:]]*}"}"
    value="${value%"${value##*[![:space:]]}"}"
    case "$value" in
      \"?*\") value="${value:1:${#value}-2}" ;;
      \'?*\') value="${value:1:${#value}-2}" ;;
    esac
    export "$key=$value"
  done <"$path"
}

for envf in /etc/pokoin/uptime-mail.env /etc/pokoin/alerts.env \
  "${HOME}/.config/pokoin/uptime-mail.env" "${HOME}/.config/pokoin/alerts.env" "${ENV_FILE:-}"; do
  load_env_file "$envf"
done

STATE_DIR="${POKOIN_UPTIME_STATE:-/var/lib/pokoin-uptime}"
TO="${POKOIN_UPTIME_MAIL_TO:-vitologiuseppe17@gmail.com}"
FROM="${POKOIN_UPTIME_MAIL_FROM:-Pokoin uptime <no-reply@pokoin.com>}"
HEALTH_URL="${POKOIN_UPTIME_HEALTH_URL:-https://api.pokoin.com/healthz}"
REMIND_SEC="${POKOIN_UPTIME_REMIND_SEC:-1800}"
CONFIRM="${POKOIN_UPTIME_CONFIRM:-2}"
LOG="${POKOIN_UPTIME_LOG:-/var/log/pokoin-uptime-mail.log}"
UA='pokoin-uptime-mail/1'

mkdir -p "$STATE_DIR" 2>/dev/null || STATE_DIR="${HOME}/.local/state/pokoin-uptime"
mkdir -p "$STATE_DIR" 2>/dev/null || true
mkdir -p "$(dirname "$LOG")" 2>/dev/null || LOG="${STATE_DIR}/uptime.log"

STATUS_FILE="$STATE_DIR/status"
LAST_MAIL_FILE="$STATE_DIR/last_mail"
SINCE_FILE="$STATE_DIR/since"
DOWN_STREAK_FILE="$STATE_DIR/down_streak"
UP_STREAK_FILE="$STATE_DIR/up_streak"

ts() { date -u +'%Y-%m-%dT%H:%M:%SZ'; }
log() { printf '%s %s\n' "$(ts)" "$*" | tee -a "$LOG" >/dev/null; }

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT

code="$(curl -sS -o "$tmp" -w '%{http_code}' --max-time 12 -A "$UA" "$HEALTH_URL" 2>/dev/null || true)"
if [ -z "$code" ]; then
  code=000
fi
body="$(head -c 2000 "$tmp" 2>/dev/null || true)"

ok=0
if [ "$code" = "200" ] && grep -q '"ok":true' "$tmp" 2>/dev/null; then
  ok=1
elif [ "$code" = "200" ] && ! grep -q '"ok":false' "$tmp" 2>/dev/null; then
  ok=1
fi

now_epoch="$(date +%s)"
confirmed="$(cat "$STATUS_FILE" 2>/dev/null || echo unknown)"
since="$(cat "$SINCE_FILE" 2>/dev/null || true)"
last_mail="$(cat "$LAST_MAIL_FILE" 2>/dev/null || true)"
last_mail="${last_mail:-0}"
down_streak="$(cat "$DOWN_STREAK_FILE" 2>/dev/null || echo 0)"
up_streak="$(cat "$UP_STREAK_FILE" 2>/dev/null || echo 0)"
case "$down_streak" in *[!0-9]*) down_streak=0 ;; esac
case "$up_streak" in *[!0-9]*) up_streak=0 ;; esac

send_mail() {
  local subject="$1"
  local text="$2"
  python3 - "$TO" "$FROM" "$subject" "$text" <<'PY'
import json, os, smtplib, ssl, subprocess, sys, urllib.request
from email.message import EmailMessage
from email.utils import formatdate, make_msgid

to, from_header, subject, body = sys.argv[1:5]

msg = EmailMessage()
msg["To"] = to
msg["From"] = from_header
msg["Subject"] = subject
msg["Date"] = formatdate(localtime=True)
msg["Message-ID"] = make_msgid(domain="pokoin.com")
msg.set_content(body)

def via_sendmail():
    for cmd in (["sendmail", "-t", "-oi"], ["mail", "-s", subject, to]):
        try:
            if cmd[0] == "mail":
                subprocess.run(cmd, input=body.encode(), check=True)
            else:
                subprocess.run(cmd, input=msg.as_bytes(), check=True)
            return True
        except (FileNotFoundError, subprocess.CalledProcessError):
            continue
    return False

smtp_host = os.environ.get("POKOIN_UPTIME_SMTP_HOST", "").strip()

def via_our_mail_server():
    """Our own Stalwart submission: mail.pokoin.com. 465 is implicit TLS, any other port must
    upgrade with STARTTLS. A TLS or login failure ends the send here: it never continues in
    plaintext, and it never quietly falls through to a third party."""
    try:
        port = int((os.environ.get("POKOIN_UPTIME_SMTP_PORT") or "587").strip())
    except ValueError:
        raise SystemExit("mail failed: POKOIN_UPTIME_SMTP_PORT is not a number")
    context = ssl.create_default_context()
    if port == 465:
        # 465 speaks TLS from the first byte: there is no plaintext window to upgrade out of.
        smtp = smtplib.SMTP_SSL(smtp_host, port, context=context, timeout=20)
    else:
        smtp = smtplib.SMTP(smtp_host, port, timeout=20)
    with smtp:
        smtp.ehlo()
        if port != 465:
            smtp.starttls(context=context)
            smtp.ehlo()
        user = os.environ.get("POKOIN_UPTIME_SMTP_USER", "").strip()
        password = os.environ.get("POKOIN_UPTIME_SMTP_PASS", "").strip()
        if user:
            smtp.login(user, password)
        elif not smtp.has_extn("auth"):
            raise SystemExit(f"mail failed: {smtp_host} offers no AUTH and POKOIN_UPTIME_SMTP_USER is empty")
        smtp.send_message(msg)

if smtp_host:
    try:
        via_our_mail_server()
    except SystemExit:
        raise
    except Exception as err:
        # One line, and no second try: a half-open TLS session must not become a plaintext one.
        raise SystemExit(f"mail failed: {smtp_host} port {os.environ.get('POKOIN_UPTIME_SMTP_PORT') or '587'}: {type(err).__name__}: {err}")
    raise SystemExit(0)

resend_key = (
    os.environ.get("POKOIN_UPTIME_RESEND_API_KEY")
    or os.environ.get("RESEND_API_KEY")
    or ""
).strip()

if resend_key:
    payload = json.dumps({
        "from": from_header,
        "to": [to],
        "subject": subject,
        "text": body,
    }).encode()
    req = urllib.request.Request(
        "https://api.resend.com/emails",
        data=payload,
        method="POST",
        headers={
            "Authorization": f"Bearer {resend_key}",
            "Content-Type": "application/json",
            "User-Agent": "Mozilla/5.0 (X11; Linux x86_64) pokoin-uptime-mail/1",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            if 200 <= resp.status < 300:
                raise SystemExit(0)
    except SystemExit:
        raise
    except Exception as err:
        last = err
        if hasattr(err, "read"):
            try:
                last = err.read().decode("utf-8", "replace")[:300]
            except Exception:
                pass
        raise SystemExit(f"resend failed: {last}")

if via_sendmail():
    raise SystemExit(0)

last_err = None
for mx, port in (("gmail-smtp-in.l.google.com", 25), ("gmail-smtp-in.l.google.com", 587)):
    try:
        with smtplib.SMTP(mx, port, timeout=20) as smtp:
            smtp.ehlo()
            if port == 587:
                smtp.starttls()
                smtp.ehlo()
            smtp.send_message(msg)
        raise SystemExit(0)
    except SystemExit:
        raise
    except Exception as err:
        last_err = err
raise SystemExit(f"mail failed: {last_err}")
PY
}

maybe_mail() {
  local kind="$1"
  local subject="$2"
  local text="$3"
  if [ "$kind" = "reminder" ]; then
    if [ "$((now_epoch - last_mail))" -lt "$REMIND_SEC" ]; then
      log "skip reminder (${REMIND_SEC}s)"
      return 0
    fi
  fi
  if send_mail "$subject" "$text"; then
    echo "$now_epoch" >"$LAST_MAIL_FILE"
    log "mailed ${kind} to ${TO}"
  else
    log "mail failed ${kind}"
    return 1
  fi
}

summary="$(printf 'time: %s\nurl: %s\nhttp: %s\nconfirmed: %s\nbody:\n%s\n' "$(ts)" "$HEALTH_URL" "$code" "$confirmed" "$body")"

if [ "$ok" = "1" ]; then
  echo 0 >"$DOWN_STREAK_FILE"
  up_streak=$((up_streak + 1))
  echo "$up_streak" >"$UP_STREAK_FILE"
  if [ "$confirmed" = "down" ] && [ "$up_streak" -ge "$CONFIRM" ]; then
    maybe_mail up "Pokoin is back" "$(printf 'Pokoin /healthz is 200 again.\n\n%s\n' "$summary")" || exit 1
    echo up >"$STATUS_FILE"
  elif [ "$confirmed" != "down" ]; then
    echo up >"$STATUS_FILE"
  else
    log "up pending ${up_streak}/${CONFIRM} http=${code}"
    exit 0
  fi
  log "up http=${code}"
  exit 0
fi

echo 0 >"$UP_STREAK_FILE"
down_streak=$((down_streak + 1))
echo "$down_streak" >"$DOWN_STREAK_FILE"
if [ "$confirmed" != "down" ] && [ "$down_streak" -ge "$CONFIRM" ]; then
  echo "$now_epoch" >"$SINCE_FILE"
  maybe_mail down "Pokoin is down" "$(printf 'Pokoin /healthz is not OK. Public pages should show “We are working on a solution.”\n\n%s\n' "$summary")" || exit 1
  echo down >"$STATUS_FILE"
elif [ "$confirmed" = "down" ]; then
  maybe_mail reminder "Pokoin is still down" "$(printf 'Pokoin /healthz is still not OK (since %s).\n\n%s\n' "${since:-unknown}" "$summary")" || exit 1
else
  log "down pending ${down_streak}/${CONFIRM} http=${code}"
  echo up >"$STATUS_FILE"
  exit 0
fi
log "down http=${code}"
exit 0
