#!/usr/bin/env python3
"""Payload, de-duplication and delivery regressions for the expansions watch.

Runs the script against a saved check report and a local one-request HTTP server: no
CardTrader, no Postgres, no real Lucina. The token tests write a file whose contents must
never appear in anything the script prints.
"""
import http.server
import importlib.util
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
from unittest.mock import patch

SCRIPTS = pathlib.Path(__file__).parent
spec = importlib.util.spec_from_file_location("poko_expansions_watch", SCRIPTS / "poko-expansions-watch.py")
watch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(watch)

# A trimmed `pokoin-newset upstream --json` answer: one set spotted in each of two games,
# one set that arrived but never became browsable, and one satellite that could not read.
REPORT = {
    "schema_version": 1,
    "checked_at": "2026-12-15T23:00:00Z",
    "fingerprint": "00000000abcd0123",
    "first_run": False,
    "total_live_expansions": 4193,
    "games": [
        {"game": "one_piece", "game_id": 15, "db": "pokoin_one_piece", "live_count": 41,
         "db_count": 40, "missing_count": 1, "new_count": 1, "error": None},
        {"game": "pokemon", "game_id": 5, "db": "pokoin_marketplace", "live_count": 4012,
         "db_count": 4010, "missing_count": 2, "new_count": 1, "error": None},
        {"game": "vanguard", "game_id": 10, "db": "pokoin_vanguard", "live_count": 0,
         "db_count": 0, "missing_count": 0, "new_count": 0,
         "error": "psql on pokoin-marketplace-postgres-15t/pokoin_vanguard exited 2"},
    ],
    "new_since_last_check": [
        {"game": "one_piece", "game_id": 15, "expansion_id": 5101, "code": "op-10",
         "name": "Invincible Iron", "first_seen_at": "2026-12-15T23:00:00Z", "in_db": False},
        {"game": "pokemon", "game_id": 5, "expansion_id": 4962, "code": "cm1d",
         "name": "Mega Sky Streak", "first_seen_at": "2026-12-15T23:00:00Z", "in_db": False},
    ],
    "recent_missing": [],
    "missing_from_db": [
        {"game": "one_piece", "game_id": 15, "expansion_id": 5101, "code": "op-10",
         "name": "Invincible Iron", "first_seen_at": "2026-12-01T00:00:00Z", "in_db": False},
        {"game": "pokemon", "game_id": 5, "expansion_id": 4962, "code": "cm1d",
         "name": "Mega Sky Streak", "first_seen_at": "2026-12-15T23:00:00Z", "in_db": False},
        {"game": "pokemon", "game_id": 5, "expansion_id": 4137, "code": "swshp-P",
         "name": "Ancient Promo", "first_seen_at": "2026-01-01T00:00:00Z", "in_db": False},
    ],
    "needs_integration": [
        {"game": "pokemon", "expansion_id": 4959, "code": "cm1c", "name": "Mega Spectral Tides",
         "created_at": "2026-12-14", "projected": False, "has_symbol_file": False},
    ],
    "seen_expansion_ids": [4137, 4959, 4962, 5100, 5101],
    "first_seen": {"4962": "2026-12-15T23:00:00Z"},
}
QUIET = {
    "schema_version": 1, "checked_at": "2026-12-16T23:00:00Z", "fingerprint": "0000000000000000",
    "first_run": False, "total_live_expansions": 4193, "games": REPORT["games"][:2],
    "new_since_last_check": [], "recent_missing": [], "missing_from_db": [],
    "needs_integration": [], "seen_expansion_ids": [4137], "first_seen": {},
}
FIRST = dict(QUIET, recent_missing=[
    {"game": "pokemon", "game_id": 5, "expansion_id": 4962, "code": "cm1d",
     "name": "Mega Sky Streak", "first_seen_at": "2026-12-16T23:00:00Z", "in_db": False}],
    new_since_last_check=[], first_run=True)
UNPROJECTED = REPORT["needs_integration"][0]
PROJECTED = dict(UNPROJECTED, projected=True)
TOKEN = "test-bearer-fixture"


def silence(function):
    """Run `function()` with stdout and stderr captured: returns (code, out, err)."""
    out, err = io.StringIO(), io.StringIO()
    with patch.object(sys, "stdout", out), patch.object(sys, "stderr", err):
        return function(), out.getvalue(), err.getvalue()


class CommandTest(unittest.TestCase):
    def test_the_check_is_asked_for_json_and_a_filed_state(self):
        argv = watch.check_command("/opt/pokoin-newset", "/var/lib/poko/upstream.json")
        self.assertEqual(argv, ["/opt/pokoin-newset", "upstream", "--json", "--state",
                                "/var/lib/poko/upstream.json", "--write-state"])
        self.assertIn("--write-state", argv, "a watcher that cannot remember re-announces the same set")
        self.assertNotIn("--apply", argv, "the upstream check has no write to authorize")
        self.assertEqual(argv.count("--state"), 1)

    def test_the_check_can_be_asked_not_to_remember(self):
        argv = watch.check_command("pokoin-newset", "/tmp/s.json", write_state=False,
                                   recent_days=30, pokemon_only=True)
        self.assertNotIn("--write-state", argv)
        self.assertEqual(argv[argv.index("--recent-days") + 1], "30")
        self.assertIn("--pokemon-only", argv)

    def test_the_binary_and_the_state_file_have_home_defaults(self):
        self.assertEqual(watch.resolve_binary(), os.path.expanduser(watch.DEFAULT_BINARY))
        self.assertEqual(watch.resolve_binary("/srv/x"), "/srv/x")
        self.assertEqual(watch.resolve_state(), os.path.expanduser(watch.DEFAULT_STATE))
        self.assertTrue(watch.resolve_state().endswith("upstream-state.json"))
        # The default is the check's own path, so a manual run and the watch agree.
        self.assertEqual(watch.resolve_state(),
                         os.path.expanduser("~/.local/state/pokoin-newset/upstream-state.json"))
        with patch.dict(os.environ, {"POKOIN_NEWSET_BIN": "/from/env/pokoin-newset"}):
            self.assertEqual(watch.resolve_binary(), "/from/env/pokoin-newset")
            self.assertEqual(watch.resolve_binary("/wins"), "/wins", "--bin still wins")

    def test_the_lucina_route_is_built_from_the_base_url(self):
        self.assertEqual(watch.inbound_url("http://127.0.0.1:8787"),
                         "http://127.0.0.1:8787/api/secretary/reach/inbound")
        self.assertEqual(watch.inbound_url("http://localhost:9/"),
                         "http://localhost:9/api/secretary/reach/inbound")
        with patch.dict(os.environ, {"LUCINA_API_URL": "http://10.0.0.2:8787"}):
            self.assertEqual(watch.inbound_url(), "http://10.0.0.2:8787/api/secretary/reach/inbound")
            self.assertEqual(watch.inbound_url("http://127.0.0.1:8787"),
                             "http://127.0.0.1:8787/api/secretary/reach/inbound")


class PayloadTest(unittest.TestCase):
    def test_the_message_is_the_facts_of_the_check(self):
        payload = watch.build_payload(REPORT)
        self.assertEqual(payload["from"], "poko")
        self.assertEqual(payload["project"], "pokoin")
        self.assertEqual(payload["workflow"], "pokoin_new_expansions")
        self.assertEqual(payload["subject"], "CardTrader new expansions check")
        self.assertEqual(payload["fingerprint"], "00000000abcd0123")
        self.assertEqual(payload["checked_at"], "2026-12-15T23:00:00Z")
        self.assertEqual([row["expansion_id"] for row in payload["new_expansions"]], [5101, 4962])
        self.assertEqual([row["expansion_id"] for row in payload["needs_integration"]], [4959])
        self.assertTrue(payload["open_workspace_question"])
        text = payload["text"]
        self.assertIn("2026-12-15T23:00:00Z", text)
        self.assertIn("3 tracked games", text)
        self.assertIn("4193 live expansions", text)
        self.assertIn('4962 cm1d "Mega Sky Streak"', text)
        self.assertIn('5101 op-10 "Invincible Iron"', text)
        # Grouped by game, in game order, so the list reads as two games of one set.
        self.assertLess(text.index("one_piece (1)"), text.index("pokemon (1)"), text)
        # An import that arrived and stopped is named with what it lacks.
        self.assertIn('4959 cm1c "Mega Spectral Tides"', text)
        self.assertIn("not projected into the catalog", text)
        # The game the check could not read is said out loud: silence would read as a
        # clean night.
        self.assertIn("The check could not read: vanguard", text)
        # `missing_from_db` is context, not news: an old promo is not in the message.
        self.assertNotIn("Ancient Promo", text)

    def test_a_run_with_nothing_new_says_exactly_that(self):
        payload = watch.build_payload(QUIET)
        self.assertEqual(payload["new_expansions"], [])
        self.assertEqual(payload["needs_integration"], [])
        self.assertFalse(payload["open_workspace_question"], "nothing to ask about")
        self.assertIn("No expansion the last check had not already seen", payload["text"])
        self.assertNotIn("Spotted expansions", payload["text"])
        self.assertEqual(payload["fingerprint"], "0000000000000000")

    def test_a_first_run_hands_over_the_recent_list_not_an_empty_one(self):
        payload = watch.build_payload(FIRST)
        self.assertEqual([row["expansion_id"] for row in payload["new_expansions"]], [4962])
        self.assertIn('4962 cm1d "Mega Sky Streak"', payload["text"])
        self.assertIn("First run", payload["text"])
        self.assertTrue(payload["open_workspace_question"])

    def test_a_set_that_only_needs_integrating_still_opens_the_question(self):
        report = dict(QUIET, needs_integration=[UNPROJECTED])
        payload = watch.build_payload(report)
        self.assertEqual(payload["new_expansions"], [])
        self.assertTrue(payload["open_workspace_question"])
        text = watch.build_text(dict(QUIET, needs_integration=[PROJECTED]))
        self.assertIn("no symbol file in the checkout", text)
        self.assertNotIn("not projected", text)

    def test_no_decide_sends_the_facts_and_asks_nothing(self):
        payload = watch.build_payload(REPORT, decide=False)
        self.assertTrue(payload["new_expansions"], "the facts still go")
        self.assertFalse(payload["open_workspace_question"])

    def test_a_report_with_holes_still_builds(self):
        payload = watch.build_payload({"games": [{"game": "magic", "error": "psql exited 1"}]})
        self.assertIn("an unknown time", payload["text"])
        self.assertIn("The check could not read: magic", payload["text"])
        self.assertEqual(payload["fingerprint"], "")
        self.assertEqual(payload["checked_at"], "")
        self.assertFalse(payload["open_workspace_question"])
        self.assertEqual(watch.spotted({"new_since_last_check": [], "recent_missing": []}), [])

    def test_rows_without_a_code_or_name_are_still_listed(self):
        self.assertEqual(watch.describe({"expansion_id": 42, "code": "", "name": None}),
                         '42 - "unnamed"')
        self.assertEqual(watch.group_by_game([{"game": None, "expansion_id": 1}]).keys(), {"unknown"})
        rows = [{"game": "magic", "expansion_id": 7}, {"game": "magic", "expansion_id": 9},
                {"game": "digimon", "expansion_id": 3}]
        groups = watch.group_by_game(rows)
        self.assertEqual(list(groups), ["digimon", "magic"])
        self.assertEqual([row["expansion_id"] for row in groups["magic"]], [9, 7], "newest id first")


class TokenTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.root = pathlib.Path(self.folder.name)
        self.token_file = self.root / "token"
        self.token_file.write_text(TOKEN + "\n")
        self.report_file = self.root / "report.json"
        self.report_file.write_text(json.dumps(REPORT))

    def test_the_token_file_is_found_in_the_documented_order(self):
        self.assertEqual(watch.token_path(str(self.token_file)), str(self.token_file))
        with patch.dict(os.environ, {"LUCINA_TOKEN_FILE": str(self.token_file)}):
            self.assertEqual(watch.token_path(), str(self.token_file))
            with patch.dict(os.environ, {"SECRETARY_TOKEN_FILE": "/other/token"}):
                self.assertEqual(watch.token_path(), str(self.token_file), "LUCINA wins")
        with patch.dict(os.environ, {"SECRETARY_TOKEN_FILE": str(self.token_file)}):
            os.environ.pop("LUCINA_TOKEN_FILE", None)
            self.assertEqual(watch.token_path(), str(self.token_file))
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(watch.token_path(), watch.DEFAULT_TOKEN_FILE)
        token, problem = watch.read_token(str(self.token_file))
        self.assertIsNone(problem)
        self.assertEqual(token, TOKEN, "the trailing newline is not part of the token")

    def test_a_missing_token_is_an_error_naming_the_path_only(self):
        missing = str(self.root / "absent")
        token, problem = watch.read_token(missing)
        self.assertIsNone(token)
        self.assertIn(missing, problem)
        code, out, err = silence(lambda: watch.main(
            ["--input-json", str(self.report_file), "--token-file", missing]))
        self.assertEqual(code, 2)
        self.assertIn("no Lucina token at", err)
        self.assertNotIn(TOKEN, out + err)

    def test_an_empty_token_file_is_refused_rather_than_posting_bearer_nothing(self):
        empty = self.root / "empty"
        empty.write_text("  \n")
        token, problem = watch.read_token(str(empty))
        self.assertIsNone(token)
        self.assertIn("is empty", problem)

    def test_the_token_never_appears_in_what_the_script_prints(self):
        def refuse(request, *args, **kwargs):
            raise urllib.error.HTTPError(request.full_url, 401, "Unauthorized", {},
                                         io.BytesIO(b'{"error":"bad bearer"}'))

        with patch.object(watch.urllib.request, "urlopen", refuse):
            code, out, err = silence(lambda: watch.main([
                "--input-json", str(self.report_file),
                "--token-file", str(self.token_file),
                "--url", "http://127.0.0.1:9"]))
        self.assertEqual(code, 1, "a refused message is a failed run")
        self.assertNotIn(TOKEN, out, "the payload goes to stdout only under --dry-run")
        self.assertNotIn(TOKEN, err)
        self.assertIn("HTTP 401", err)

    def test_a_connection_failure_is_reported_without_leaking_anything(self):
        def refuse(*args, **kwargs):
            raise OSError("connection refused")

        with patch.object(watch.urllib.request, "urlopen", refuse):
            code, out, err = silence(lambda: watch.main([
                "--input-json", str(self.report_file), "--token-file", str(self.token_file)]))
        self.assertEqual(code, 1)
        self.assertIn("request failed", err)
        self.assertNotIn(TOKEN, out + err)


class DryRunTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.report_file = pathlib.Path(self.folder.name) / "report.json"
        self.report_file.write_text(json.dumps(REPORT))

    def run_dry(self, *extra):
        def no_network(*args, **kwargs):
            self.fail("--dry-run must not call Lucina")

        with patch.object(watch.urllib.request, "urlopen", no_network):
            code, out, err = silence(lambda: watch.main(
                ["--input-json", str(self.report_file), "--dry-run"] + list(extra)))
        return code, out, err

    def test_the_payload_is_printed_and_nothing_is_sent(self):
        code, out, err = self.run_dry()
        self.assertEqual(code, 0)
        payload = json.loads(out)  # stdout is the payload alone, so it parses
        self.assertEqual(payload["workflow"], watch.WORKFLOW)
        self.assertEqual(len(payload["new_expansions"]), 2)
        self.assertTrue(payload["open_workspace_question"])
        self.assertIn("dry run", err)

    def test_no_decide_clears_the_question_in_the_payload_too(self):
        _, out, _ = self.run_dry("--no-decide")
        self.assertFalse(json.loads(out)["open_workspace_question"])

    def test_a_check_that_failed_is_not_reported_as_a_quiet_night(self):
        broken = pathlib.Path(self.folder.name) / "broken.json"
        broken.write_text("{ not json")
        code, out, err = silence(lambda: watch.main(["--input-json", str(broken), "--dry-run"]))
        self.assertEqual(code, 2)
        self.assertIn("did not answer with JSON", err)
        self.assertEqual(out, "", "no payload is built from a broken check")

    def test_a_failing_binary_is_a_problem_and_not_an_empty_report(self):
        failed = subprocess.CompletedProcess(["pokoin-newset"], 1, "",
                                             "ssh: could not resolve hostname")
        with patch.object(watch.subprocess, "run", lambda *a, **k: failed):
            report, problem = watch.read_report(None)
        self.assertIsNone(report)
        self.assertIn("exited 1", problem)
        self.assertIn("could not resolve", problem)

    def test_a_binary_that_answers_with_a_bare_array_is_refused(self):
        path = pathlib.Path(self.folder.name) / "array.json"
        path.write_text("[1,2,3]")
        report, problem = watch.read_report(str(path))
        self.assertIsNone(report)
        self.assertIn("not an object", problem)

    def test_the_check_is_run_with_the_paths_it_was_given(self):
        done = subprocess.CompletedProcess([], 0, json.dumps(QUIET), "")
        seen = {}

        def fake_run(argv, **kwargs):
            seen["argv"] = argv
            seen["timeout"] = kwargs.get("timeout")
            return done

        with patch.object(watch.subprocess, "run", fake_run):
            report, problem = watch.read_report(None, binary="/b/pokoin-newset",
                                                state="/s/upstream.json", timeout=42)
        self.assertIsNone(problem)
        self.assertEqual(report["checked_at"], QUIET["checked_at"])
        self.assertEqual(seen["argv"][:2], ["/b/pokoin-newset", "upstream"])
        self.assertEqual(seen["argv"][seen["argv"].index("--state") + 1], "/s/upstream.json")
        self.assertEqual(seen["timeout"], 42)


class ServerTest(unittest.TestCase):
    """One real request to a local server: the route, the header and the body."""

    body = None
    headers = None
    path = None

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            length = int(self.headers.get("Content-Length", 0))
            ServerTest.body = json.loads(self.rfile.read(length))
            ServerTest.headers = dict(self.headers)
            ServerTest.path = self.path
            self.send_response(getattr(ServerTest, "status_code", 202))
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"ok":true,"messageId":"m-1"}')

        def log_message(self, *args):
            pass

    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ServerTest.Handler)
        thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(lambda: (self.server.shutdown(), thread.join(5)))
        self.addCleanup(self.server.server_close)
        self.token = pathlib.Path(self.folder.name) / "token"
        self.token.write_text(TOKEN)
        self.report = pathlib.Path(self.folder.name) / "report.json"
        self.report.write_text(json.dumps(REPORT))
        ServerTest.status_code = 202
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def test_the_message_is_posted_to_the_inbound_route(self):
        code, out, err = silence(lambda: watch.main([
            "--input-json", str(self.report), "--token-file", str(self.token), "--url", self.url]))
        self.assertEqual(code, 0, err)
        self.assertEqual(self.path, watch.INBOUND_PATH)
        self.assertEqual(self.headers["Authorization"], f"Bearer {TOKEN}")
        self.assertEqual(self.headers["Content-Type"], "application/json")
        self.assertEqual(self.body["workflow"], watch.WORKFLOW)
        self.assertEqual(self.body["subject"], watch.SUBJECT)
        self.assertEqual([row["expansion_id"] for row in self.body["new_expansions"]], [5101, 4962])
        self.assertTrue(self.body["open_workspace_question"])
        printed = out + err
        self.assertNotIn(TOKEN, printed, "the token is a header, never a printed word")
        self.assertIn("posted 00000000abcd0123", printed)

    def test_the_script_is_runnable_as_a_program(self):
        result = subprocess.run([sys.executable, str(SCRIPTS / "poko-expansions-watch.py"),
                                 "--input-json", str(self.report), "--token-file", str(self.token),
                                 "--url", self.url], capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.body["needs_integration"][0]["expansion_id"], 4959)
        self.assertNotIn(TOKEN, result.stdout + result.stderr)
        self.assertIn("2 spotted, 1 to integrate", result.stdout)

    def test_no_decide_reaches_the_payload_over_the_wire(self):
        result = subprocess.run([sys.executable, str(SCRIPTS / "poko-expansions-watch.py"),
                                 "--input-json", str(self.report), "--token-file", str(self.token),
                                 "--url", self.url, "--no-decide"],
                                capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.body["open_workspace_question"])
        self.assertTrue(self.body["new_expansions"])

    def test_a_missing_input_file_is_named_and_no_post_is_made(self):
        code, out, err = silence(lambda: watch.main([
            "--input-json", str(pathlib.Path(self.folder.name) / "absent.json"),
            "--token-file", str(self.token), "--url", self.url]))
        self.assertEqual(code, 2)
        self.assertIn("could not read", err)
        self.assertIsNone(self.path, "nothing reached the server")


    def test_state_is_written_only_after_confirmed_post(self):
        root = pathlib.Path(self.folder.name)
        state_path = root / "cardtrader-expansions.json"
        fake_bin = root / "fake-newset"
        fake_bin.write_text(
            "#!/usr/bin/env python3\nimport pathlib, sys\n"
            "assert '--write-state' not in sys.argv\n"
            f"print(pathlib.Path({str(self.report)!r}).read_text())\n"
        )
        fake_bin.chmod(0o755)
        # Failing POST must NOT write state
        ServerTest.status_code = 500
        code, _out, _err = silence(lambda: watch.main([
            "--bin", str(fake_bin), "--state", str(state_path),
            "--token-file", str(self.token), "--url", self.url]))
        self.assertEqual(code, 1)
        self.assertFalse(state_path.exists())
        # Confirmed POST persists state atomically
        ServerTest.status_code = 200
        code, _out, err = silence(lambda: watch.main([
            "--bin", str(fake_bin), "--state", str(state_path),
            "--token-file", str(self.token), "--url", self.url]))
        self.assertEqual(code, 0, err)
        self.assertTrue(state_path.exists())
        saved = json.loads(state_path.read_text())
        self.assertEqual(saved["fingerprint"], "00000000abcd0123")

if __name__ == "__main__":
    unittest.main()
