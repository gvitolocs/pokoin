#!/usr/bin/env bash
# Runs the formal proofs of tools/pokoin-ops: the Verus file, and with --with-rattle the AnTT model
# and the Rattle mirror of the same policy core. .github/workflows/pokoin-ops-ci.yml, docs/CI.md.
#
# Usage: scripts/verify-pokoin-ops-proofs.sh [--with-rattle] [--help]
#
# The Verus binary is the first of: $VERUS_BIN, `command -v verus`,
# $HOME/tools/verus/<version>/verus-x86-linux/verus, $HOME/tools/verus/verus-x86-linux/verus.
# VERUS_VERSION names the third one (0.2026.12.06.d8ac11a unless set) and is the version CI downloads
# and checks; the versionless path is the fallback for a release unpacked straight under ~/tools/verus.
#
# --with-rattle (or RATTLE_REPO set) also runs the Rattle toolchain, which needs that checkout:
#   RATTLE_REPO  the rattle repository, holding rattle/library and antt/lib
#   RATTLE_BIN   the rattle binary (command -v rattle, then $RATTLE_REPO/rattle/build/rattle,
#                then $RATTLE_REPO/target/release/rattle)
#   ANTT_BIN     the antt binary (command -v antt, then $RATTLE_REPO/rattle/build/cargo/release/antt,
#                then $RATTLE_REPO/target/release/antt)
# A missing tool is a failure with the variable that would have named it: nothing here is skipped quietly.
# Exit: 0 every proof that was asked for verified, 1 a proof failed, 2 a tool is missing or the flags are wrong.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
verus_version="${VERUS_VERSION:-0.2026.12.06.d8ac11a}"
proof="$repo/tools/pokoin-ops/verus/ops_policy_proof.rs"
rattle_dir="$repo/tools/pokoin-ops/rattle"
with_rattle=0

die() { echo "verify-pokoin-ops-proofs: $*" >&2; exit 2; }
say() { echo "== $*"; }
fail() { echo "verify-pokoin-ops-proofs: $*" >&2; exit 1; }
# first_exe <candidate>...: prints the first argument that names an executable file, and returns 1 when
# none does. Empty arguments are skipped, so a `command -v` that found nothing is simply not a candidate.
first_exe() {
  local c
  for c in "$@"; do
    if [[ -n "$c" && -x "$c" ]]; then
      printf '%s\n' "$c"
      return 0
    fi
  done
  return 1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --with-rattle) with_rattle=1 ;;
    -h | --help) awk 'NR == 1 { next } !/^#/ { exit } { sub(/^# ?/, ""); print }' "$0"; exit 0 ;;
    *) die "unknown argument $1 (see --help)" ;;
  esac
  shift
done

[[ -f "$proof" ]] || die "$proof is not in this checkout"

verus_bin=""
if [[ -n "${VERUS_BIN:-}" ]]; then
  [[ -x "$VERUS_BIN" ]] || die "VERUS_BIN is not an executable file: $VERUS_BIN"
  verus_bin="$VERUS_BIN"
elif command -v verus >/dev/null 2>&1; then
  verus_bin="$(command -v verus)"
elif [[ -x "$HOME/tools/verus/$verus_version/verus-x86-linux/verus" ]]; then
  # The release this script names, unpacked in its own versioned directory (what CI and the download
  # step of .github/workflows/pokoin-ops-ci.yml produce).
  verus_bin="$HOME/tools/verus/$verus_version/verus-x86-linux/verus"
elif [[ -x "$HOME/tools/verus/verus-x86-linux/verus" ]]; then
  # The path pokoin-rust/verus/run.sh documents: a release unpacked straight under ~/tools/verus.
  verus_bin="$HOME/tools/verus/verus-x86-linux/verus"
else
  die "no Verus found: set VERUS_BIN, put verus on PATH, or install it to \$HOME/tools/verus/$verus_version/verus-x86-linux/"
fi

say "verus: $verus_bin"
"$verus_bin" --version 2>/dev/null || true
"$verus_bin" "$proof" || fail "the Verus proof of $proof did not verify"
say "verus ok"

[[ "$with_rattle" == 1 || -n "${RATTLE_REPO:-}" ]] || exit 0
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
[[ -d "${RATTLE_REPO:-}" ]] || die "--with-rattle needs RATTLE_REPO (a rattle checkout); it is unset or not a directory"
core_lib="$RATTLE_REPO/rattle/library/core/src/lib.rt"
[[ -f "$core_lib" ]] || die "$core_lib is not there: is RATTLE_REPO the rattle repository?"

rattle_bin="${RATTLE_BIN:-}"
if [[ -z "$rattle_bin" ]]; then
  # The rattle checkout builds into rattle/build; a plain cargo target tree is the older layout.
  rattle_bin="$(first_exe "$(command -v rattle 2>/dev/null)" \
    "$RATTLE_REPO/rattle/build/rattle" "$RATTLE_REPO/target/release/rattle")" || true
fi
[[ -x "$rattle_bin" ]] || \
  die "no rattle binary: set RATTLE_BIN or build it in $RATTLE_REPO (looked on PATH, in $RATTLE_REPO/rattle/build and in $RATTLE_REPO/target/release)"
antt_bin="${ANTT_BIN:-}"
if [[ -z "$antt_bin" ]]; then
  antt_bin="$(first_exe "$(command -v antt 2>/dev/null)" \
    "$RATTLE_REPO/rattle/build/cargo/release/antt" "$RATTLE_REPO/target/release/antt")" || true
fi
[[ -x "$antt_bin" ]] || \
  die "no antt binary: set ANTT_BIN or build it in $RATTLE_REPO (looked on PATH, in $RATTLE_REPO/rattle/build/cargo/release and in $RATTLE_REPO/target/release)"

say "antt: $rattle_dir/antt/Lib.antt"
# AnTT reads `name` and `src` before it reads anything else: the project is named for the model it
# admits and its sources are the directory the file sits in. The three library mounts are named by
# path, so the whole file is written beside a copy of the model in a private directory: this checkout
# is never left holding a generated project file.
mkdir -p "$work/antt"
cp "$rattle_dir/antt/Lib.antt" "$work/antt/Lib.antt"
cat >"$work/antt/antt-project.json" <<JSON
{
  "name": "ops_policy",
  "src": ".",
  "mounts": {
    "std": "$RATTLE_REPO/antt/lib",
    "native": "$RATTLE_REPO/antt/lib/native",
    "solver": "$RATTLE_REPO/antt/lib/solver"
  }
}
JSON
for d in "$RATTLE_REPO/antt/lib" "$RATTLE_REPO/antt/lib/native" "$RATTLE_REPO/antt/lib/solver"; do
  [[ -d "$d" ]] || die "antt library mount is missing: $d"
done
(cd "$work/antt" && "$antt_bin" check --allow-native-ext nat,list,char,string Lib.antt) || fail "the AnTT model did not admit"
say "antt ok"

say "rattle: $rattle_dir/src/main.rt"
"$rattle_bin" build --unproved --library-crates core,std --crate-name ops_policy \
  --output "$work/ops_policy_rattle" \
  "core=$core_lib" \
  "ops_policy=$rattle_dir/src/main.rt,core" || fail "the Rattle build of main.rt failed"
[[ -x "$work/ops_policy_rattle" ]] || fail "rattle produced no executable at $work/ops_policy_rattle"
"$work/ops_policy_rattle" || fail "the Rattle runtime assertions of main.rt did not hold"
say "rattle ok"
echo "verify-pokoin-ops-proofs: all asked-for proofs verified"
