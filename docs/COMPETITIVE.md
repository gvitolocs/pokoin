# Competitive (Limitless TCG Backend & Pokoin CDN Assets)

`/marketplace/competitive` is powered live by `GET /api/marketplace-competitive` in `pokoin-rust` (`crates/catalog-api/src/market/competitive.rs`), backed by PostgreSQL (`limitless_public_*` & `limitless_players`, migration `scripts/sql/156_competitive_limitless_v2.sql`).

Data is scraped daily from `limitlesstcg.com` on `nespc` using **LucinaNet** (`~/services/limitless-scraper/limitless_lucinet.py`, `pokoin-limitless-daily.timer` + resumable `pokoin-limitless-backfill.service`) and synced automatically to `nezopt` writer Postgres (replicated to `pi-home`) and both CDNs (`pokoin-limitless-sync.timer`).

Every picture on `/marketplace/competitive` is **same-origin Pokoin**:

`/card-images/competitive/{sprites|formats|scans|flags|sets|blog}/…`

Production `pokoin.com/card-images/*` proxies to `https://cdn.pokoin.com` (`/srv/pokoin/card-images/objects/competitive` on `pi-home`, mirrored on `nezopt` leftover CDN). Only missing assets are downloaded; never hotlink Limitless CDNs.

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
