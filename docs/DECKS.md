# My decks: how a card gets from its publisher to the deck builder

The deck builder needs to know of every card what it is: a creature or an energy, its cost, its colours, which printings
are the same card. This page follows that knowledge through every step, and says for each step what connects it to the
next one. Saved decks themselves are in [API.md](API.md) ("Saved decks").

```text
 TCGCSV (daily card file)        CardTrader, Cardmarket, TCGplayer (catalogue imports)
        │ 1                              │ 2
        ▼                                ▼
 snapshot folder on nespc        one catalogue database per game, pictures on cdn.pokoin.com
        │                                │
        │      3  pokoin_product_links   │        which product is which card
        │      (database tcgprices)      │
        └──────────────┬─────────────────┘
                       ▼ 4   job deck-card-facts (every night)
             match · map · group · pack · check
                       ▼ 5
      public.deck_card_lists: one row per game (writer on nespc → replica on the Pi)
                       ▼ 6   GET /api/deck-cards?game=<id>
      Cloudflare → the browser's own store → memory
                       ▼ 7   market/src/decks/deck-pack.js → deck-index.js
             search, filters, rules, statistics, prices of your deck
```

## The steps and what connects them

| # | Step | Where it runs, when | It reads | It leaves behind | The key to the next step |
| --- | --- | --- | --- | --- | --- |
| 1 | The day's card file | `tcgcsv-daily.timer` on Oracle, stored on `nespc` at about 21:30 UTC ([PRICE_DUMPS.md](PRICE_DUMPS.md)) | tcgcsv.com | `…/tcgcsv/latest/raw/<category>/<group>/ProductsAndPrices.csv.gz` | `productId` |
| 2 | Our catalogue | `pokoin-all-cardtrader-daily.timer` at 23:00 UTC and the importers of [NEW_SET_IMPORT.md](NEW_SET_IMPORT.md) | CardTrader, Cardmarket, TCGplayer | `marketplace_search_candidates` in each game's database | `card_id` (twice the catalogue id) |
| 3 | Which product is which card | after the day's prices: CardTrader's own ids, then `pokoin-tcgplayer-match` ([TCGPLAYER_MATCH.md](TCGPLAYER_MATCH.md)) | 1 and 2 | `pokoin_product_links (game, card_id, product_id, active)` | `card_id` ↔ `productId` |
| 4 | Card facts | `pokoin-deck-snapshot.timer` (06:15 UTC) hands the snapshot to the cluster, CronJob `deck-card-facts` (06:45 UTC) runs `pokoin-api job deck-card-facts --game=all --apply` | 1, 2 and 3 | the packed list of each game | `game_id` |
| 5 | The stored list | the writer; streaming replication carries it to the Pi | | `deck_card_lists`: `version`, `printings`, `cards`, `body` | `version` |
| 6 | The answer | `catalog-api` `reads::deck_cards`, on the Pi and on the pods | one row by its primary key | the stored bytes, unchanged | `ETag` `"dc.<version>.br"` |
| 7 | The page | the visitor's browser | the answer | an index in memory | `key` (the card), `cardId` (a printing) |

A new card is in the deck builder the morning after its catalogue import. Nothing has to be done for it by hand.

## Step 4 in detail: from two lists to one

Code: `pokoin-rust/apps/api/src/jobs/deck_card_facts/`.

1. **Read** (`csv.rs`, `mod.rs`). All product files of the game's categories, its active links, its single cards.
   Several finishes of one product are one product.
2. **Match** (`matching.rs`). Every card of ours looks for its product, and the first rule that fits wins: `link` (step
   3), `number_name` (same collector number and same name, both normalised), `name` (every product of that name agrees on
   kind, cost and colours). A card without a product is left out and counted.
3. **Map** (`mapping.rs`). Each game writes its columns differently (`extCardType`, `extColor`, `extCost`, …). One function
   per game turns them into `kind`, `cost`, `colors` and `stats`, and makes the **rule key**: what the rules of that game
   count as the same card. For most games that is the name, for some the card number, for Pokémon creatures the name with
   the card's text. Tokens, markers and other things that never go into a deck are dropped.
4. **Group and pack** (`pack.rs`). Printings with the same rule key become one card. A plain printing with a picture
   leads, the newest first. A card keeps at most 24 printings.
5. **Check and store.** The packed list is read back and must equal the original. A list with fewer than 80 % of the
   printings stored before is refused and the old one stays. The same content has the same `version`, and then nothing is
   written at all.

Without `--apply` the job only reports: one JSON line per game with `cards`, `matched`, `bySource`, `kinds`, `playable`,
`bytes`, `version`.

## Why the list looks the way it does

Nobody ever asks for one row of it: a deck builder searches the whole game while you type, so the whole game goes to the
browser once. That decides the format.

- **Columns instead of rows, tables for what repeats, differences for ids** (`c1v2`,
  [COMPACT_ENCODING.md](rust-migration/COMPACT_ENCODING.md)). Set names, kinds and colours are said once. Ids climb in
  small steps because cards are ordered by them.
- **Nothing is sent that can be worked out.** The key of most cards is their name in small letters; a picture's address is
  folder, id and name. Only the exceptions are sent. `pack.rs` writes the codes, `deck-pack.js` reads them, and both are
  tested against the same file, `market/src/decks/deck-pack.sample.json`.
- **Compressed once, at the highest level** (brotli 11), when the list changes, and not at every request at a low one.
  Cloudflare hands such a body on as it is.
- **Plain JSON inside.** A binary format would save little after compression, and every visitor would download a decoder.
- In the database the column is stored without a second compression (`storage external`).

Measured on a full copy of 28 games with 382,001 printings (2027-01-02):

| | One row per printing | One packed list per game |
| --- | --- | --- |
| Table with its indexes | 101 MB | 3.5 MB |
| Download, all games together | 9.9 MB | 3.3 MB |
| Download, Magic / Pokémon / One Piece | 2.5 MB / 1.8 MB / 146 KB | 838 KB / 733 KB / 53 KB |
| Time to read Magic in the browser's engine | 54 ms | 22 ms |
| A second run without news | rewrites every row | writes nothing |

## Step 6 and 7: what the visitor's browser does

- It asks for `br`; the body, its `ETag` and its `Content-Encoding` come straight from the row. A client without brotli
  gets the same document unpacked. `If-None-Match` with the current version is a 304 and the body is not even read from
  the database.
- `max-age=3600`, and for a week after that the old list is used at once while a new one is fetched behind it.
- `loadDeckCards` looks in memory, then in the browser's Cache Storage (`pokoin-deck-cards-v2`, newest list per game),
  then on the network. A stored list opens the page at once and is checked behind it.
- Printings and picture addresses of a card are worked out when they are first shown, not for 100,000 printings at the start.
- Rules (`deck-rules.js`), statistics (`deck-stats.js`), pasted lists (`deck-text.js`) and the "I own it" marks
  (`deck-owned.js`) all work on that index. A saved deck keeps `key` and `cardId`, never the card's facts.

## Pictures and names

Pictures come from step 2 and live on `cdn.pokoin.com`; the list only carries their codes. Asian cards keep an English
title, and the native name stands in its own field of the card page; the search of the deck builder uses the English one.

## When something is wrong

| What you see | Where to look |
| --- | --- |
| A game has no cards | `select game_id, version, cards, built_at from deck_card_lists`; then the log of the last `deck-card-facts` job |
| New set missing | Is it in the catalogue (step 2)? Then `matched` against `cards` in the job's line: no product, or no link yet |
| A card has the wrong cost or kind | `mapping.rs`, with a test that holds the product's own columns |
| Two different cards are one, or one card is two | the rule key in `mapping.rs` |
| `refused` in the log | A source came in short. The old list is still served; look at the snapshot folder first |
| Old list after a run | Cloudflare keeps an answer for an hour |

Run one game by hand, first to look, then for real:

```sh
pokoin-api job deck-card-facts --game=one_piece
pokoin-api job deck-card-facts --game=one_piece --apply
```

It needs `TCGCSV_SNAPSHOT_DIR` (the folder that holds `raw/`), `TCGCSV_DATABASE_URL` (the links) and the marketplace
databases. All games take about a minute and 700 MB of memory.

## Adding a game

1. Add `("<game_id>", &[<category id>])` to `GAMES` in `mod.rs`.
2. If the general mapping is not enough, write `map_<game>` in `mapping.rs`, with a test.
3. Run the job without `--apply` and look at `bySource` and `kinds`: unknown kinds and a low `matched` are the signs of a
   wrong column.
4. Give the game its rules in `market/src/decks/deck-rules.js` (sizes, copies, sections) and its test.
5. Run with `--apply`. The website needs no release for it.

## Going back

The release before this one reads `deck_card_facts` (`scripts/sql/196_…`). 198 drops that table and is applied only when
every server runs the new release; its revert puts the empty table back. `scripts/sql-reverts/197_…` removes the lists.
The job rebuilds them from the sources at any time, so no list is ever the only copy of anything.
