#!/usr/bin/env bash
# Runs one job of .github/workflows/js-ci.yml: scripts/js-run-group.sh GROUP. docs/CI.md.
# The line of GROUP in scripts/js-test-groups.txt gives the working directory and the command; the tracked test files
# (scripts/js-test-inventory.sh --files GROUP) are the files it runs, relative to the working directory.
# One process per file, the files one after the other, and the command is asked for the TAP reporter so each file's own
# `# tests`/`# fail` summary is what gets counted. A file fails the job when it reports a failing test or exits
# non-zero, when it reports no test of its own (no summary, a summary of zero tests, or the file itself as the one
# test it reports), or when it outlives JS_RUN_GROUP_TIMEOUT seconds (default 120) and is then reported as not
# finished and never counted: a run cannot go green on the part of the group that finished. The files after a file
# that did not finish still run. A failing file's own output is printed in full, every other file gets one short
# line, and the last line is the total. Exit 0 only when every file passed.
set -euo pipefail
set -f # the globs of the groups file are words, never expanded by the shell
[[ $# -eq 1 ]] || { echo "usage: $0 GROUP" >&2; exit 2; }
root=$(git rev-parse --show-toplevel)
group=$1
line=$(awk -F'\t' -v g="$group" '$1 == g { print; exit }' "$root/scripts/js-test-groups.txt")
[[ -n $line ]] || { echo "no group named $group" >&2; exit 2; }
IFS=$'\t' read -r _ wd cmd _ <<<"$line"
mapfile -t files < <(bash "$root/scripts/js-test-inventory.sh" --files "$group")
[[ ${#files[@]} -gt 0 ]] || { echo "group $group matches no test file" >&2; exit 1; }
limit=${JS_RUN_GROUP_TIMEOUT:-120}
[[ $limit =~ ^[1-9][0-9]*$ ]] || { echo "JS_RUN_GROUP_TIMEOUT is a whole number of seconds per file: $limit" >&2; exit 2; }
rel=()
for f in "${files[@]}"; do
  if [[ $wd == . ]]; then rel+=("$f"); else rel+=("${f#"$wd"/}"); fi
done
cd "$root/$wd"
log=$(mktemp "${TMPDIR:-/tmp}/js-run-group.XXXXXX")
trap 'rm -f "$log"' EXIT
echo "js-run-group: $group: ${#rel[@]} files in $wd, one process of at most $limit s each: $cmd"
reasons=''
add_reason() { if [[ -n $reasons ]]; then reasons="$reasons, $1"; else reasons=$1; fi; }
# node reports a test file that declares no test as one passing test named after the file, so `# tests 1` is not proof
# that anything ran. It is the file when the single top-level line of its output carries the file's path and no test
# is reported under that line; a file with a test of its own has another name at the top level, or a nested one.
is_the_file_itself() {
  local name nested
  name=$(awk '/^(not )?ok [0-9]+ - /{ n++; if (n == 1) { name = $0; sub(/^(not )?ok [0-9]+ - /, "", name); sub(/ #.*$/, "", name) } } END{ if (n == 1) print name }' "$log")
  nested=$(grep -cE '^[[:space:]]+(not )?ok [0-9]+ - ' "$log" || true)
  [[ -n $name ]] && [[ $nested -eq 0 ]] && [[ $name == *"$f" || $name == "${f##*/}" ]]
}
nfiles=0; ntests=0; nfail=0; nbad=0
for f in "${rel[@]}"; do
  nfiles=$((nfiles + 1))
  rc=0
  # shellcheck disable=SC2086 # the command is a space separated word list
  timeout -k 5 "$limit" $cmd --test-reporter=tap "$f" >"$log" 2>&1 || rc=$?
  tests=$(awk '/^# tests /{v=$3} END{print v}' "$log")
  fails=$(awk '/^# fail /{v=$3} END{print v}' "$log")
  reasons=''
  case $rc in
    124 | 137)
      # Cut off before it ended by itself: what it managed to print says nothing about the rest of the file, so it
      # counts as neither a pass nor a number of tests, and only the files after it can still be trusted.
      add_reason "did not finish within ${limit}s"
      ;;
    *)
      if [[ $rc -ne 0 ]]; then add_reason "exited $rc"; fi
      if [[ ! $tests =~ ^[0-9]+$ ]] || [[ ! $fails =~ ^[0-9]+$ ]]; then
        add_reason 'reported no summary'
      else
        no_test=''
        if [[ $fails -eq 0 ]]; then
          if [[ $tests -eq 0 ]] || { [[ $tests -eq 1 ]] && is_the_file_itself; }; then no_test=yes; fi
        fi
        if [[ -n $no_test ]]; then
          add_reason 'reported no test'
        elif [[ $fails -gt 0 ]]; then
          add_reason "$fails failing test"
        fi
        if [[ -z $no_test ]]; then
          ntests=$((ntests + tests))
          nfail=$((nfail + fails))
        fi
      fi
      ;;
  esac
  if [[ -n $reasons ]]; then
    nbad=$((nbad + 1))
    echo "js-run-group: $group: $f FAILED: $reasons" >&2
    cat "$log" >&2
  else
    echo "js-run-group: $f: $tests tests, $fails failed"
  fi
done
echo "js-run-group: $group: $nfiles files, $ntests tests, $nfail failures, $nbad not passed"
if [[ $nbad -gt 0 ]]; then exit 1; fi
