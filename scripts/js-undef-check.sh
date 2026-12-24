#!/usr/bin/env bash
# The undefined-name gate: ESLint's `no-undef`, one rule, over the JavaScript that ships. On main it reported six
# findings over five lines — `accountIsOneDayReady` in a promise chain whose `catch` swallowed the throw, a `firstTimer`
# in the wrong page's clean-up, and `game`/`pricingChoicePatch` in ScanDesk — and no test reached any of them. The rule
# and its globals live in solid/eslint.config.mjs. docs/CI.md, "JavaScript tests".
#
#   scripts/js-undef-check.sh    lint solid/src, market/src and workers with the pinned eslint of solid/
#                               (needs `npm ci --no-audit --no-fund` in solid/, as the `solid` job does)
#
# This is deliberately not a line of scripts/js-test-groups.txt: that file is the list of the files a gate job RUNS AS
# TESTS — scripts/js-test-inventory.sh reads it to prove every tracked test file executes, and scripts/check-features.sh
# reads it to prove a docs/FEATURES.toml proof runs. A group whose globs are every source file would satisfy both
# without executing anything, so the linter keeps its own file list here.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
eslint_bin="$root/solid/node_modules/eslint/bin/eslint.js"
folders=(solid/src market/src workers)

die() { echo "js-undef-check: $*" >&2; exit 1; }
[[ $# -eq 0 ]] || die "usage: $0"
[[ -f $eslint_bin ]] || die "eslint is not installed: run npm ci --no-audit --no-fund in solid/"

mapfile -t files < <(git -C "$root" ls-files -- "${folders[@]}" | grep -E '\.(js|jsx)$' || true)
[[ ${#files[@]} -gt 0 ]] || die "no tracked .js or .jsx file under ${folders[*]}"

cd "$root"
# Every file of the list is named on the command line, never globbed by ESLint, so a file the config does not match is
# reported as a warning rather than skipped in silence, and --max-warnings 0 turns that warning into this exit 1. The
# count is printed last: a run that linted fewer files than it was given cannot read as a pass.
status=0
node solid/node_modules/eslint/bin/eslint.js -c solid/eslint.config.mjs --max-warnings 0 "${files[@]}" || status=$?
echo "js-undef-check: ${#files[@]} files in ${folders[*]} given to eslint, exit $status"
exit $status
