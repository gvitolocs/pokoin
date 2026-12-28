# Formal Verification of `pokoin-ops` Policy Core (Verus + Rattle/AnTT)

This directory contains machine-checked proofs of the pure policy invariants used by `tools/pokoin-ops/src/ops_policy.rs`:

- **Bounded journal lookback** (`bounded_lookback_since`): guarantees `out <= now` and `now - out <= max_lookback` for every `u64` timestamp, eliminating the unbounded `journalctl --since` OOM loop when `state.json` is stale.
- **Monotonic cursor** (`advance_cursor`): never regresses under NTP/clock skew.
- **Bounded streaming scan & termination** (`bounded_scan_step`, `bounded_scan_loop`): byte counter never wraps or exceeds `max_bytes`, with a strict termination measure `decreases max_bytes - scanned`.
- **Overflow-free percentile indexing** (`percentile_index`): exact `u128` half-up nearest-rank index, proved `< len` for all `len > 0` up to `u64::MAX`.
- **Additive immediate-alert filter monotonicity** (`merge_immediate_patterns`, `lemma_merge_immediate_never_narrows`): executable Verus model over all 4 branches (`None`, `Some("")`, single-pattern pass-through, multi-pattern union) proving extra drop-in patterns (`POKOIN_SENTINEL_IMMEDIATE_EXTRA*`) never narrow an unset/empty base and preserve every base and extra match.
- **Saturating backup retention** (`prune_drop_count`): never wraps and preserves `keep` snapshots when `total >= keep`.

## Reproducing Verus verification

```bash
verus tools/pokoin-ops/verus/ops_policy_proof.rs
# Expected: verification results:: 13 verified, 0 errors
```

## Reproducing Rattle + AnTT verification

1. **Rattle native binary build + runtime assertions** (`tools/pokoin-ops/rattle/src/main.rt`):
   ```bash
   $RATTLE_BIN build --unproved --library-crates core,std --crate-name ops_policy \
     --output /tmp/ops_policy_rattle \
     core="$RATTLE_REPO/rattle/library/core/src/lib.rt" \
     ops_policy=tools/pokoin-ops/rattle/src/main.rt,core
   /tmp/ops_policy_rattle
   ```
2. **AnTT proof kernel check** (`tools/pokoin-ops/rattle/antt/Lib.antt`):
   Generate a local `antt-project.json` pointing `mounts` (`std`, `native`, `solver`) at `$RATTLE_REPO/antt/lib{,/native,/solver}` and run:
   ```bash
   $ANTT_BIN check --allow-native-ext nat,list,char,string Lib.antt
   # Expected: 19 declaration(s) admitted, 0 rejected, 0 with holes
   ```
