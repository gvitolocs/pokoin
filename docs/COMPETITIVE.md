# Competitive (Limitless TCG Backend & Pokoin CDN Assets)

`/marketplace/competitive` is powered live by `GET /api/marketplace-competitive` in `pokoin-rust` (`crates/catalog-api/src/market/competitive.rs`), backed by PostgreSQL (`limitless_public_*` & `limitless_players`, migration `scripts/sql/156_competitive_limitless_v2.sql`).

Data is scraped daily from `limitlesstcg.com` on `nespc` using **LucinaNet** (`~/services/limitless-scraper/limitless_lucinet.py`, `pokoin-limitless-daily.timer` + resumable `pokoin-limitless-backfill.service`) and synced automatically to `nespc` writer Postgres (replicated to `pi-home`) and both CDNs (`pokoin-limitless-sync.timer`).

Every picture on `/marketplace/competitive` is **same-origin Pokoin**:

`/card-images/competitive/{sprites|formats|scans|flags|sets|blog}/…`

Production `pokoin.com/card-images/*` proxies to `https://cdn.pokoin.com` (`/srv/pokoin/card-images/objects/competitive` on `pi-home`, mirrored on `nespc` leftover CDN). Only missing assets are downloaded; never hotlink Limitless CDNs.

## API Views (`GET /api/marketplace-competitive`)

| Query | Returns |
| --- | --- |
| `?view=overview` (default) | Format, counts, top decks, recent/upcoming tournaments, JP City Leagues, posts, tools |
| `?view=tournaments&tab=completed\|upcoming\|city&types=...&formats=...&regions=...&q=...&page=1` | Paginated tournaments |
| `?tournamentId=:id` | Tournament metadata, standings, aggregated event metagame, decklists |
| `?view=decks&format=standard\|expanded\|all&rank=points\|share\|wins&q=...&page=1` | Paginated archetypes |
| `?deckId=:id` | Archetype detail, core cards (linked to Pokoin marketplace), results, top players, decklists |
| `?decklistId=:id` | 60-card decklist grouped by Pokémon / Trainer / Energy with live Pokoin marketplace card links |
| `?view=players&rank=points\|earnings\|day2\|top8\|wins&region=...&q=...&page=1` | Paginated rankings |
| `?playerId=:id` | Player profile and tournament finish history |
| `?view=sets` | All Limitless sets with era, release date, card count, playability % |
| `?view=cards&set=...&q=...&page=1` | Searchable competitive card catalog |
| `?cardId=:id` | Card detail, Pokoin marketplace link, archetype usage, recent decklists |

## URL helpers

`market/src/competitive-assets.js` (re-exported from `market/src/competitive.js`):

- `SPRITE(name)` → `/card-images/competitive/sprites/{name}.png`
- `FORMAT(id)` → `/card-images/competitive/formats/{id}.png`
- `FLAG(cc)` → `/card-images/competitive/flags/{cc}.svg`
- `SET_ICON(code)` → `/card-images/competitive/sets/{CODE}.png`
- `scanUrl(set, num)` → `/card-images/competitive/scans/{SET}_{NNN}_R_EN.png`

Tests:
- `node --test market/src/competitive.test.js`
- `cargo test -p pokoin-catalog-api competitive`

## Deck cards and the catalog

A deck names a card by set code and number. `limitless_public_cards.marketplace_card_id` is its card in our catalog: the price on the deck page and the match on the sell page come from it. The scraper links by name with the set or the number, which leaves cards open and can name another printing. `pokoin-api job competitive-link-cards` (`pokoin-rust/apps/api/src/jobs/competitive_links.rs`) does the rest for Pokémon:

- **Which card:** the set of the code (`cardtrader_pokemon_expansions`; `DECK_SETS` in the job holds the codes that differ), the same number, and a name that says the same card. Among several, the plain printing.
- **Basic energies** of a set we do not have get the newest plain printing.
- **A link that is there** changes only when the right card is in the catalog and the link names another number or set.
- **Without `--apply`** it writes nothing and prints what it would do: the counts, the corrected cards and the cards that stay open.

The other eight games (`--game=<id>`, `--game=all` for every game, `competitive_links/games.rs`) read their own catalog databases. A card is found by its code (`OP11-041`); Lorcana, Star Wars and Riftbound catalogs have only numbers, so there the name and the number have to agree. The plain printing of the card's own set is taken, a missing row is added, and a row whose name is only the code gets the card's name.

It runs nightly after the scrapers: `infra/k3s/pokoin-competitive-links.yaml`. A set whose cards stay open usually has a code of its own: add it to `DECK_SETS`.

## Multi-TCG Competitive Support

Migration `157_competitive_multigame.sql` adds `game_id` across all `limitless_public_*` tables and `limitless_players`, plus `marketplace_path` and `image_url` on `limitless_public_cards`. `GET /api/marketplace-competitive` accepts `?game=<id>` (or `x-pokoin-game`) for all 9 Limitless TCGs:

- `pokemon` (`/marketplace/competitive`) — `limitlesstcg.com`
- `one_piece` (`/one-piece/marketplace/competitive`) — `onepiece.limitlesstcg.com` + `play.limitlesstcg.com`
- `digimon` (`/digimon/marketplace/competitive`) — `play.limitlesstcg.com` (`DCG`) + `limitlesstcg.com/bandai/dcg`
- `gundam` (`/gundam/marketplace/competitive`) — `play.limitlesstcg.com` (`GUNDAM`) + `limitlesstcg.com/bandai/gundam`
- `dragon_ball_super` (`/dragon-ball-super/marketplace/competitive`) — `play.limitlesstcg.com` (`FW`/`DBS`) + `limitlesstcg.com/bandai/{fw,dbs}`
- `lorcana` (`/lorcana/marketplace/competitive`) — `play.limitlesstcg.com` (`LORCANA`) + `limitlesstcg.com/lorcana`
- `star_wars` (`/star-wars/marketplace/competitive`) — `play.limitlesstcg.com` (`SWU`) + `limitlesstcg.com/swu`
- `battle_spirits_saga` (`/battle-spirits-saga/marketplace/competitive`) — `play.limitlesstcg.com` (`BSS`) + `limitlesstcg.com/bandai/bss`
- `riftbound` (`/riftbound/marketplace/competitive`) — `play.limitlesstcg.com` (`RB`) + `limitlesstcg.com/riftbound`

Non-Pokémon rows namespace their primary keys as `<game_id>:<raw_id>` while the API exposes clean per-game URLs. Daily incremental scraping runs on `nespc` via LucinaNet (`pokoin-limitless-multigame-daily.timer`) and syncs to `nezopt` Postgres (streaming to `pi-home`) and both CDN stores via `pokoin-limitless-sync.timer`.

### Multi-game API import (`competitive-import`)

`pokoin-api job competitive-import [--game=<id>] [--max=<requests>] [--apply]` (`pokoin-rust/apps/api/src/jobs/competitive_import.rs`) fetches tournaments, standings, players, decklists and cards for the eight non-Pokémon games directly from Limitless' public API (`https://play.limitlesstcg.com/api`, no key) and fills uncarded numeric One Piece list pages (`one_piece:<number>`) from `https://onepiece.limitlesstcg.com`.

- **Scope & safety:** Only the eight non-Pokémon games (`one_piece`, `digimon`, `gundam`, `dragon_ball_super`, `lorcana`, `star_wars`, `battle_spirits_saga`, `riftbound`); Pokémon rows are never read for writing or modified. Dry run by default (`--max=20`, writes nothing); `--apply` commits one transaction per event (`--max=1500`).
- **Rate limits & resume:** Obeys `RateLimit` (`r=`/`t=`) with a hard client ceiling of 10 API requests per 60 s (and 1 One Piece list page per second; `--lists-only` reads only those pages and may run beside the other). Completed events record `raw.api = {"at": ..., "lists": n}` so stopped runs resume where they left off; events under 7 days old are refreshed and events with fewer than 4 players or pre-2015 dates are filtered/cleaned.
- **Archetypes & cleanup:** Recomputes per-game archetype points, share, rank, featured list and core cards (>= 40% inclusion over the last 180 days or last 200 events), drops stale/invalid core cards (such as menu links) and replaces `Select Options` placeholder formats with the newest event's format. Emits one JSON summary line with per-game counts and `complete: true|false`.
