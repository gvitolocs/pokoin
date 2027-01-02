#!/usr/bin/env python3
"""Hand the CardTrader new-expansions check to Poko, and through it to Lucina.

  scripts/poko-expansions-watch.py                      # run the check, report it
  scripts/poko-expansions-watch.py --dry-run            # print the payload, post nothing
  scripts/poko-expansions-watch.py --input-json r.json  # report a saved check

The check itself is `pokoin-newset upstream`, which is read-only against CardTrader and
Postgres and writes only its own state file; this script adds no write of its own and
makes one network call, the POST to Lucina. The message it sends is what the check
*saw* — counts, ids, codes, names — and never a recommendation: deciding what a new set
is worth is the secretary's and the user's job, not a watcher's. `open_workspace_question`
is the only thing this script asserts about the facts, and `--no-decide` takes even that
back. Tests: scripts/poko-expansions-watch.test.py.
"""
import argparse
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

SUBJECT = 'CardTrader new expansions check'
WORKFLOW = 'pokoin_new_expansions'
INBOUND_PATH = '/api/secretary/reach/inbound'
DEFAULT_URL = 'http://127.0.0.1:8790'
DEFAULT_TOKEN_FILE = '/home/nez/.config/lucina-server/token'
DEFAULT_BINARY = '~/.local/bin/pokoin-newset'
DEFAULT_STATE = '~/.local/state/pokoin-newset/upstream-state.json'
USER_AGENT = 'pokoin-expansions-watch/1.0'


def resolve_binary(value=None):
    """The check to run: --bin, then $POKOIN_NEWSET_BIN, then the installed default."""
    return str(Path((value or os.environ.get('POKOIN_NEWSET_BIN') or DEFAULT_BINARY)).expanduser())


def resolve_state(value=None):
    """The state file to hand the check. Honors --state, then LUCINA_UPSTREAM_DATA_DIR
    (sharing the snapshot Lucina iOS chat reads), else the user-local default."""
    if value:
        return str(Path(value).expanduser())
    upstream_dir = os.environ.get('LUCINA_UPSTREAM_DATA_DIR')
    if upstream_dir:
        return str(Path(upstream_dir).expanduser() / 'cardtrader-expansions.json')
    return str(Path(DEFAULT_STATE).expanduser())


def check_command(binary, state, write_state=True, recent_days=None, pokemon_only=False, db_host=None):
    """The check's own argv. `--json` alone is printed, so stdout is parseable."""
    argv = [binary, 'upstream', '--json', '--state', state]
    if write_state:
        argv.append('--write-state')
    if pokemon_only:
        argv.append('--pokemon-only')
    if recent_days is not None:
        argv += ['--recent-days', str(int(recent_days))]
    if db_host:
        argv += ['--db-host', str(db_host)]
    return argv


def read_report(path, binary=None, state=None, timeout=600, **check_kwargs):
    """The check's JSON, from a file when given one and from the binary otherwise.

    Returns (report, problem): a check that fails or answers with something that is not
    JSON is a problem to report, never an empty report — "no new expansions" and "the
    check did not run" must not look the same to whoever reads the message.
    """
    if path:
        try:
            text = Path(path).expanduser().read_text()
        except OSError as error:
            return None, f'could not read {path}: {error}'
    else:
        argv = check_command(resolve_binary(binary), resolve_state(state), **check_kwargs)
        try:
            completed = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        except (OSError, subprocess.TimeoutExpired) as error:
            return None, f'could not run {argv[0]}: {error}'
        if completed.returncode != 0:
            return None, f'{argv[0]} exited {completed.returncode}: {one_line(completed.stderr)}'
        text = completed.stdout
    try:
        report = json.loads(text)
    except ValueError as error:
        return None, f'the check did not answer with JSON: {error}'
    if not isinstance(report, dict):
        return None, 'the check answered with a JSON value that is not an object'
    return report, None


def one_line(text, limit=400):
    """Collapse a child's stderr to one quotable line."""
    return ' '.join((text or '').split())[:limit]


def spotted(report):
    """The expansions this check highlighted: the new ones, or on a first run the
    recent missing ones, since a run with no state before it cannot call anything new."""
    return report.get('new_since_last_check') or report.get('recent_missing') or []


def integrate(report):
    return report.get('needs_integration') or []


def actionable(report):
    """The rows that are somebody's work: spotted sets, and sets that arrived without
    finishing. A check that read nothing is not an empty list of work."""
    return spotted(report) + integrate(report)


def describe(row):
    """`4962 cm1d "Mega Sky Streak"` — id, code and title, which is all the check knows."""
    code = str(row.get('code') or '').strip() or '-'
    name = str(row.get('name') or '').strip() or 'unnamed'
    return f'{row.get("expansion_id", "?")} {code} "{name}"'


def group_by_game(rows):
    """{game: rows}, games in name order and each group by descending expansion id."""
    groups = {}
    for row in rows:
        groups.setdefault(str(row.get('game') or 'unknown'), []).append(row)
    for game in groups:
        groups[game].sort(key=lambda row: -(row.get('expansion_id') or 0))
    return {game: groups[game] for game in sorted(groups)}


def build_text(report):
    """The check's facts as prose. Nothing here is a decision about the set."""
    games = report.get('games') or []
    rows = spotted(report)
    lines = [
        f'CardTrader expansions check at {report.get("checked_at") or "an unknown time"}: '
        f'{len(games)} tracked games, {report.get("total_live_expansions", "?")} live expansions, '
        f'fingerprint {report.get("fingerprint") or "?"}.'
    ]
    if report.get('first_run'):
        lines.append('First run: there was no earlier state to compare with, so the list is the '
                     'sets our databases do not hold whose CardTrader ids are recent.')
    if rows:
        lines.append(f'Spotted expansions ({len(rows)}):')
        for game, group in group_by_game(rows).items():
            lines.append(f'  {game} ({len(group)}):')
            for row in group:
                lines.append(f'    {describe(row)}')
    else:
        lines.append('No expansion the last check had not already seen.')
    pending = integrate(report)
    if pending:
        lines.append(f'Imported but not browsable ({len(pending)}):')
        for row in pending:
            waiting = []
            if not row.get('projected'):
                waiting.append('not projected into the catalog')
            if not row.get('has_symbol_file'):
                waiting.append('no symbol file in the checkout')
            lines.append(f'    {describe(row)}: {", ".join(waiting) or "review"}')
    unread = sorted(str(row.get('game') or 'unknown') for row in games if row.get('error'))
    if unread:
        lines.append(f'The check could not read: {", ".join(unread)}.')
    return '\n'.join(lines)


def build_payload(report, decide=True):
    """The inbound message. Only the four keys the secretary route needs beyond text."""
    rows = spotted(report)
    return {
        'from': 'poko',
        'subject': SUBJECT,
        'text': build_text(report),
        'project': 'pokoin',
        'workflow': WORKFLOW,
        'fingerprint': report.get('fingerprint') or '',
        'checked_at': report.get('checked_at') or '',
        'new_expansions': rows,
        'needs_integration': integrate(report),
        'open_workspace_question': bool(actionable(report)) and bool(decide),
    }


def token_path(value=None):
    """Where the bearer token lives. The path is public; the contents never are."""
    return str(Path(
        value
        or os.environ.get('LUCINA_TOKEN_FILE')
        or os.environ.get('LUCINA_SECRETARY_SERVICE_TOKEN_FILE')
        or os.environ.get('SECRETARY_TOKEN_FILE')
        or DEFAULT_TOKEN_FILE
    ).expanduser())


def read_token(value=None):
    """The bearer token, trimmed. Returns (token, problem) and never echoes the secret."""
    if not value and not any(
        os.environ.get(k) for k in ('LUCINA_TOKEN_FILE', 'LUCINA_SECRETARY_SERVICE_TOKEN_FILE', 'SECRETARY_TOKEN_FILE')
    ):
        direct = (os.environ.get('SECRETARY_API_TOKEN') or '').strip()
        if direct:
            return direct, None
    path = token_path(value)
    try:
        token = Path(path).read_text().strip()
    except OSError:
        return None, f'no Lucina token at {path}: set LUCINA_TOKEN_FILE, SECRETARY_API_TOKEN or pass --token-file'
    if not token:
        return None, f'the Lucina token file {path} is empty'
    return token, None


def inbound_url(value=None):
    base = value or os.environ.get('LUCINA_API_URL') or DEFAULT_URL
    return base.rstrip('/') + INBOUND_PATH


def post(url, token, payload, timeout=30):
    """POST the message. Returns (ok, detail); detail is safe to print either way."""
    request = urllib.request.Request(
        url,
        data=json.dumps(payload).encode('utf-8'),
        method='POST',
        headers={'Content-Type': 'application/json',
                 'Accept': 'application/json',
                 'Authorization': f'Bearer {token}',
                 'User-Agent': USER_AGENT})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            return True, f'HTTP {response.status} {one_line(response.read(400).decode("utf-8", "replace"))}'
    except urllib.error.HTTPError as error:
        return False, f'HTTP {error.code} {one_line(error.read(400).decode("utf-8", "replace"))}'
    except (OSError, ValueError) as error:
        return False, f'request failed: {error.__class__.__name__}: {error}'



def write_state_atomic(path, report):
    """Persist the verified check snapshot only after Lucina confirms receipt."""
    target = Path(path).expanduser()
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.parent / f'.{target.name}.tmp.{os.getpid()}'
    tmp.write_text(json.dumps(report, indent=2, sort_keys=False, ensure_ascii=False) + '\n')
    os.replace(tmp, target)

def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--bin', help=f'pokoin-newset to run (default $POKOIN_NEWSET_BIN or {DEFAULT_BINARY})')
    parser.add_argument('--state', help="the check's state file (default ~/.local/state/pokoin-newset/upstream-state.json)")
    parser.add_argument('--input-json', help='report this saved check instead of running one')
    parser.add_argument('--no-write-state', action='store_true',
                        help="do not let the check file its state: nothing it reports becomes 'already seen'")
    parser.add_argument('--recent-days', type=int, help="the check's own --recent-days")
    parser.add_argument('--pokemon-only', action='store_true', help="the check's own --pokemon-only")
    parser.add_argument('--db-host', help="remote SSH host running the writer Postgres container (e.g. nes@192.168.178.47)")
    parser.add_argument('--dry-run', action='store_true', help='print the payload and post nothing')
    parser.add_argument('--no-decide', action='store_true',
                        help='send the facts without asking the secretary to open a workspace')
    parser.add_argument('--url', help=f'Lucina base URL (default $LUCINA_API_URL or {DEFAULT_URL})')
    parser.add_argument('--token-file', help=f'bearer token file (default $LUCINA_TOKEN_FILE, $SECRETARY_TOKEN_FILE or {DEFAULT_TOKEN_FILE})')
    parser.add_argument('--timeout', type=int, default=600, help='seconds for the check and the POST')
    args = parser.parse_args(argv)
    if args.timeout < 1:
        parser.error('--timeout must be at least 1 second')
    return args


def main(argv=None):
    args = parse_args(argv)
    # Never advance state before Lucina confirms receipt: a failed POST must not drop news.
    report, problem = read_report(
        args.input_json,
        binary=args.bin,
        state=args.state,
        timeout=args.timeout,
        write_state=False,
        recent_days=args.recent_days,
        pokemon_only=args.pokemon_only,
        db_host=args.db_host,
    )
    if problem:
        print(f'poko-expansions-watch: {problem}', file=sys.stderr)
        return 2
    payload = build_payload(report, decide=not args.no_decide)
    if args.dry_run:
        # stdout is the payload alone, so `--dry-run | jq` works; the human line goes
        # where reading it cannot break a pipe.
        print(json.dumps(payload, indent=2, sort_keys=False, ensure_ascii=False))
        print(f'poko-expansions-watch: dry run; {len(payload["new_expansions"])} spotted, '
              f'{len(payload["needs_integration"])} to integrate, '
              f'open_workspace_question={str(payload["open_workspace_question"]).lower()}',
              file=sys.stderr)
        return 0
    token, problem = read_token(args.token_file)
    if problem:
        print(f'poko-expansions-watch: {problem}', file=sys.stderr)
        return 2
    ok, detail = post(inbound_url(args.url), token, payload, timeout=min(args.timeout, 30))
    if not ok:
        print(f'poko-expansions-watch: Lucina refused the message: {detail}', file=sys.stderr)
        return 1
    if not args.no_write_state and not args.input_json:
        try:
            write_state_atomic(resolve_state(args.state), report)
        except OSError as error:
            print(f'poko-expansions-watch: posted, but failed to write state: {error}', file=sys.stderr)
            return 1
    print(f'poko-expansions-watch: posted {payload["fingerprint"]}; '
          f'{len(payload["new_expansions"])} spotted, {len(payload["needs_integration"])} to integrate, '
          f'open_workspace_question={str(payload["open_workspace_question"]).lower()}; {detail}')
    return 0


if __name__ == '__main__':
    sys.exit(main())
