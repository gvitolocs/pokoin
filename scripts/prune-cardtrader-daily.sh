#!/usr/bin/env bash
# Bound nespc NVMe usage in ~/data/pokoin-catalog-refresh/daily/ by pruning ONLY
# bulky, regenerable per-day artifacts older than KEEP_DAYS:
#   - clip/artbox-pixel.npz (~969 MB/day) and clip/artbox-clip.npz (~129 MB/day)
#   - loose _blueprints_export-*.json (~466 MB/day)
# Compact listing-books/ (*.ctb, sellers.jsonl, seller-index.ctix ~228 MB/day)
# and status JSON files are ALWAYS preserved untouched.
set -euo pipefail

DAILY_ROOT="${1:-${POKOIN_CATALOG_DAILY_ROOT:-$HOME/data/pokoin-catalog-refresh/daily}}"
KEEP_DAYS="${POKOIN_DAILY_HEAVY_KEEP_DAYS:-7}"
DRY_RUN="${DRY_RUN:-0}"

if [[ ! -d "$DAILY_ROOT" ]]; then
  echo "prune-cardtrader-daily: missing dir $DAILY_ROOT" >&2
  exit 0
fi

cutoff=$(date -u -d "-${KEEP_DAYS} days" +%F)
freed_kb=0
pruned_days=0

for dir in "$DAILY_ROOT"/20[0-9][0-9]-[0-9][0-9]-[0-9][0-9]; do
  [[ -d "$dir" ]] || continue
  day=$(basename "$dir")
  [[ "$day" < "$cutoff" ]] || continue

  day_kb=0
  for heavy in "$dir/clip/artbox-pixel.npz" "$dir/clip/artbox-clip.npz"; do
    if [[ -f "$heavy" ]]; then
      kb=$(du -sk "$heavy" | awk '{print $1}')
      day_kb=$((day_kb + kb))
      if [[ "$DRY_RUN" != "1" ]]; then
        rm -f "$heavy"
      fi
    fi
  done

  shopt -s nullglob
  bp_files=("$dir"/_blueprints_export-*.json)
  shopt -u nullglob
  if (( ${#bp_files[@]} > 0 )); then
    kb=$(du -skc "${bp_files[@]}" | tail -1 | awk '{print $1}')
    day_kb=$((day_kb + kb))
    if [[ "$DRY_RUN" != "1" ]]; then
      rm -f "${bp_files[@]}"
    fi
  fi

  if (( day_kb > 0 )); then
    freed_kb=$((freed_kb + day_kb))
    pruned_days=$((pruned_days + 1))
  fi
done

freed_mb=$((freed_kb / 1024))
if [[ "$DRY_RUN" == "1" ]]; then
  echo "prune-cardtrader-daily: DRY_RUN would free ~${freed_mb} MB across ${pruned_days} days older than ${cutoff} (listing-books/*.ctb preserved)"
else
  echo "prune-cardtrader-daily: freed ~${freed_mb} MB across ${pruned_days} days older than ${cutoff} (listing-books/*.ctb preserved)"
fi
