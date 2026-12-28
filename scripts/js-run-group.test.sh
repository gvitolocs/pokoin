#!/usr/bin/env bash
# Proves scripts/js-run-group.sh on a throwaway git repository with its own groups file and its own node test files:
# files that pass give exit 0 and the right total, one line per file carries that file's own count, a group whose
# working directory is a subfolder runs, one file with exactly one test of its own passes while a file with no test is
# reported as having reported none and counts as no test, a failing test names its file and prints its output, a file
# that never ends is reported as not finished and the files after it still run and are counted, a group that matches no
# file fails, and a wrong call exits 2.
# Run: bash scripts/js-run-group.test.sh
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
runner="$here/js-run-group.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/js-run-group-test.XXXXXX")
trap 'rm -rf "$work"' EXIT

# The runner starts a process per file and cuts a file off with timeout; without either it could not be proven at all,
# so a missing one is a failure of this test rather than a skipped one.
command -v node >/dev/null 2>&1 || { echo "FAIL node is not installed, and the runner runs node test files" >&2; exit 1; }
command -v timeout >/dev/null 2>&1 || { echo "FAIL timeout is not installed, and the runner cuts a file off with it" >&2; exit 1; }

tab=$'\t'
limit=120
n=0; failed=0
expect() { # expect <exit code wanted> <name> <output pattern or ''> [group]
  local want=$1 name=$2 pat=$3 out rc=0
  shift 3
  out=$(cd "$work" && JS_RUN_GROUP_TIMEOUT="$limit" bash "$runner" "$@" 2>&1) || rc=$?
  n=$((n + 1))
  if [[ $rc -ne $want ]] || { [[ -n $pat ]] && ! grep -qF -- "$pat" <<<"$out"; }; then
    echo "FAIL $name: exit $rc (wanted $want), output: $out" >&2
    failed=$((failed + 1))
  else
    echo "ok $name"
  fi
}

cd "$work"
git init -q .
git config user.email t@example.invalid; git config user.name t
mkdir -p scripts all sub single broken hang
# The runner asks the inventory for the tracked files of a group, so the repository under test carries its own copy of
# that script next to its own groups file.
cp "$here/js-test-inventory.sh" scripts/js-test-inventory.sh
{
  printf 'all%s.%snode --test%sall/*.test.mjs\n' "$tab" "$tab" "$tab"
  printf 'sub%ssub%snode --test%ssub/*.test.mjs\n' "$tab" "$tab" "$tab"
  printf 'single%s.%snode --test%ssingle/*.test.mjs\n' "$tab" "$tab" "$tab"
  printf 'broken%s.%snode --test%sbroken/*.test.mjs\n' "$tab" "$tab" "$tab"
  printf 'hang%s.%snode --test%shang/*.test.mjs\n' "$tab" "$tab" "$tab"
  printf 'nothing%s.%snode --test%sno-such-dir/*.test.mjs\n' "$tab" "$tab" "$tab"
} >scripts/js-test-groups.txt

cat >all/a.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('a', () => assert.equal(1, 1));
test('b', () => assert.equal(2, 2));
EOF
cat >all/b.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('c', () => assert.ok(true));
EOF
cat >sub/c.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('d', () => assert.ok(true));
EOF
# Exactly one test of its own: the count a file with no test also reports, and the two must not be confused.
cat >single/one.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('only', () => assert.ok(true));
EOF
cat >broken/fail.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('e', () => assert.ok(true));
test('f', () => assert.equal(1, 2, 'sumiswrong'));
EOF
cat >broken/none.test.mjs <<'EOF'
import assert from 'node:assert/strict';
// A file that declares no test: nothing here is counted, and that is a finding, not a pass.
assert.ok(true);
EOF
cat >broken/pass.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('g', () => assert.ok(true));
EOF
cat >hang/a-never.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('h', () => assert.ok(true));
setInterval(() => {}, 1000); // a handle the file never releases, so the process never ends by itself
EOF
cat >hang/b-after.test.mjs <<'EOF'
import assert from 'node:assert/strict';
import { test } from 'node:test';
test('i', () => assert.ok(true));
EOF
git add -A

expect 0 "every file passing exits 0 and the total is right" "all: 2 files, 3 tests, 0 failures, 0 not passed" all
expect 0 "one line per file carries that file's own count" "all/b.test.mjs: 1 tests, 0 failed" all
expect 0 "a group whose working directory is a subfolder runs" "sub: 1 files, 1 tests, 0 failures, 0 not passed" sub
expect 0 "one test of its own is a test, not the file" "single: 1 files, 1 tests, 0 failures, 0 not passed" single

expect 1 "a failing test names its file" "broken/fail.test.mjs FAILED" broken
expect 1 "a failing test prints the file's own output in full" "sumiswrong" broken
expect 1 "a file with no test names its file" "broken/none.test.mjs FAILED: reported no test" broken
expect 1 "a file with no test is not counted as a test" "broken: 3 files, 3 tests" broken
expect 1 "the other files of a failing group still run" "broken/pass.test.mjs: 1 tests, 0 failed" broken

# a-never.test.mjs sorts first, so b-after.test.mjs is one of the files after it.
limit=3
expect 1 "a file that never ends is reported as not finished" "hang/a-never.test.mjs FAILED: did not finish within 3s" hang
expect 1 "the files after a file that never ends still run" "hang/b-after.test.mjs: 1 tests, 0 failed" hang
expect 1 "a file that never ends is never counted as passed" "hang: 2 files, 1 tests, 0 failures, 1 not passed" hang
limit=120

expect 1 "a group that matches no file fails" "matches no test file" nothing
expect 2 "a call with no group gives the usage" "usage:"
expect 2 "a call with a second argument gives the usage" "usage:" all extra
expect 2 "a group that the groups file does not name fails" "no group named" nosuchgroup

echo "$((n - failed))/$n passed"
[[ $failed -eq 0 ]]
