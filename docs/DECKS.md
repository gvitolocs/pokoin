# Deck card facts

The deck builder loads one compact card list per game from `GET /api/deck-cards?game=<id>`, backed by `public.deck_card_facts` (migration `scripts/sql/196_deck_card_facts.sql`).

## How facts get there

Run the native job from the API binary:

```sh
pokoin-api job deck-card-facts --game=<id>|all [--apply]
```

Inputs:

- `TCGCSV_SNAPSHOT_DIR`: directory holding `raw/<category id>/<group id>/ProductsAndPrices.csv.gz` with `productId`, `name`, `cleanName`, and `ext*` columns. Duplicate finish rows for the same `productId` are merged.
- `TCGCSV_DATABASE_URL`: database holding active rows in `pokoin_product_links(game, card_id, product_id, active)`.
- Each game's own marketplace database (`marketplace_search_candidates`, singles only).

Each catalog single matches a snapshot product in order:

1. `link` — active `pokoin_product_links` row.
2. `number_name` — matching normalized card number (no leading zeros, no `/total`, no rarity prefix) and normalized name (lower-case, brackets removed, letters and digits only).
3. `name` — matching normalized name when every product of that name agrees on `kind`, `cost`, and `colors`.

Without `--apply`, the job prints per-game counts (`cards`, `matched`, `stored`, `bySource`, `kinds`) and writes nothing.

With `--apply`, each game runs in one transaction: matched rows upsert (advancing `updated_at` only when a column changes) and rows for missing `card_id`s are deleted. If the new matched count is under 80% of the stored count, that game is refused and left untouched.

## Serving

`GET /api/deck-cards?game=<id>` groups rows by `rule_key`, picks the plain newest printing as the lead card (up to 24 printings per key), strips the CDN origin prefix from image paths, and caches the serialized body per game in memory until `max(updated_at)` changes (checked at most once per minute). Responses carry `Cache-Control: public, max-age=300, s-maxage=3600`, `ETag`, and `304 Not Modified` on matching `If-None-Match`. Unknown games return `404`; games without facts return an empty `cards` list.

## Adding a game

1. Add `("<game_id>", &[category_id, ...])` to `GAMES` in `pokoin-rust/apps/api/src/jobs/deck_card_facts/mod.rs`.
2. If the game uses non-default `ext*` columns or copy-limit rules, add a `map_<game>` function and dispatch arm in `mapping.rs`. Otherwise `map_generic` reads `extCardType`, `extColor`, and `extCost`.
3. Add a mapping test in `tests.rs`.
4. Run the job without `--apply`, inspect `bySource` and `kinds`, then run with `--apply`.
