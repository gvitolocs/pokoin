# Seller API: grants, connector and webhooks

How an inventory app (Card Rails, or any other platform) keeps a seller's
Pokoin stock in step and hears about their sales. It works like a CardTrader
API application: a token, a shared secret, a webhook URL and signed events.

Source: `pokoin-rust/crates/commerce/src/seller_api.rs` (tokens, event log,
delivery worker) and `handlers/seller_api.rs` (routes). Schema:
`scripts/sql/115_seller_api_grants.sql`, plus
`scripts/sql/166_seller_api_key_binding.sql` (why a listing is on the key table).

## The token is not a sign-in

| | Sign-in | Seller API grant |
| --- | --- | --- |
| What it is | Firebase ID token | `pkn_` + 43 characters, created in Profile → **Card Rails & API tokens** |
| Lifetime | 1 hour, refreshed by the app | Until the seller revokes it |
| Can do | Everything the seller can | Read and set stock, list cards, read sales, set its webhook |
| Cannot do | — | Spend or move PKN, read buyers or addresses, change the account, create tokens |
| Stored as | Not stored | sha256 only; shown once at creation |

A grant is never accepted where a sign-in is required, and the reverse. It is
unrelated to the seller's CardTrader API token, which Pokoin only ever sends
to CardTrader.

Scopes: a grant created for Card Rails has `cardrails:stock`; any other app
gets `seller:stock`. A seller holds at most 10 live grants.

"Accedi con Pokoin" in Card Rails also issues one: the Card Rails API passes
`"grant": true` to `POST /api/cardrails-token`, and the answer carries
`grant` (`pkn_…`) next to the identity. It is a `cardrails` grant labelled
**Accedi con Pokoin**; each sign-in revokes the previous one and moves its
`seller_api_listing_keys` rows onto the new grant (166), so a re-sign-in never
re-lists what the tool already listed and keeps reading the same `externalKey`;
a seller already at 10 hand-made grants gets the identity without a grant. The
shared secret is sealed with `CARDTRADER_TOKEN_ENCRYPTION_KEY`, so the Pi API
needs that variable (it already has it for CardTrader).

## Managing grants (signed-in seller)

`GET /api/seller-api-grants` → `{ grants: [{ id, client, label, scope, tokenPrefix, webhookUrl, createdAt, lastUsedAt, createdListingCount }] }`

`createdListingCount` is how many of the seller's live listings that token
created (`binding = 'created'` key, `source = pokoin_user_listing`, never pushed
to another market). It is what the profile panel shows next to the token and
what **Remove its listings** would take down.

`POST /api/seller-api-grants` with `{ action, … }`:

| action | Body | Result |
| --- | --- | --- |
| `create` | `client` (app name), `label` | `{ grant, token, sharedSecret }` — the only time the token is returned |
| `revoke` | `id` | The token stops working at once; its undelivered webhooks are dropped |
| `webhook` | `id`, `url` | Sets the webhook URL by hand (empty clears it) |
| `test` | `id` | Queues a `webhook.test` event for that grant |
| `unlist-created` | `id` | `{ ok: true, unlisted }` — takes off the shelf only the live listings that token created. Its CardTrader imports, Scan Desk batches, and any listing that carries a `ct:` id are never touched. The token may be live or already revoked; a repeat unlists 0. |

## Connector (the app, with its grant)

`POST /api/cardrails/connector` — `cardrails:stock` grants only. This is the
URL Card Rails is configured with (`POKOIN_CARDRAILS_CONNECTOR_URL`).

`POST /api/seller-api/v1` — any grant. Same body, same answers.

Header `Authorization: Bearer pkn_…`, JSON body `{ "action": … }`:

| action | Body | Answer |
| --- | --- | --- |
| `connect` / `info` | — | `{ scope, client, accountRef, accountName, cardmarketLinked: false, webhookUrl, sharedSecret, locations }` |
| `scan-settings` | — | `{ batchId, scanSettings }` — latest open (otherwise latest submitted) scan batch defaults, normalized for Card Rails; read-only and seller-scoped. Includes game, language, finish, condition, flags, quantity, merge policy and the exact location/stack/start position. Also `pricingGroupId` and `pricingStrategyId` (string or null, at most one set): the batch's pricing. |
| `pricing-groups` | — | `{ groups: [{ id, name, strategyId, strategyName, summary, autoDaily, listingCount }], strategies: [{ id, name, summary }] }` — the seller's pricing groups and named strategies, for a tool's pricing picker before a batch is loaded |
| `price-quote` | `items` (≤ 500, as `list`), `pricingGroupId?` / `pricingStrategyId?` (also per item) | `{ quotes: [{ itemId, strategyId, pricingGroupId, status, compPkn, askPkn, pricePkn, priceEurCents }], pknPerEurCent }`: what the pricer would price each row at; read-only. [pricer-cardrails-contract.md](pricer-cardrails-contract.md) |
| `pricing-strategy-save` / `pricing-strategy-delete` | `strategy` / `id` | `{ strategy, strategies }` / `{ strategies }`: the account's named strategies, with the Pricer's checks |
| `locations` | — | `{ locations: [{ label }] }` — storage locations on the seller's live stock |
| `webhook` | `url` | `{ webhookUrl, sharedSecret }` — like CardTrader's `PATCH /app` |
| `listings` | `cursor?`, `limit?` (≤ 500) | `{ listings: [{ listingId, cardId, game, name, setName, collectorNumber, condition, language, quantity, status, pricePkn, priceEurCents, reverse, firstEdition, signed, altered, foilState, location, updatedAt, lastSoldMinEurCents, externalKey, ctProductId }], cursor }` |
| `sold-prices` | `items` (≤ 500, id, identity.publicId, condition, language, printing, firstEdition) | `{ prices: [{ itemId, publicId, minEurCents, priceSource }], windowDays: 30 }`; exact sold facets first, CardTrader tile minimum if absent, null if neither exists |
| `stock` | `listingId`, `targetQuantity` (0–99), `channel?` | `{ confirmed: true, listingId, quantity, status, changed }` |
| `list` | `item`, `idempotencyKey`, `channel?`, `pricingGroupId?` / `pricingStrategyId?` (also per item) | `{ confirmed: true, listingId, stockMode: "absolute", created, matched? }`, plus `pricingGroupId` / `pricingStrategyId`, `priced`, `pricePkn`, `status`, `pricingError?` when the call named pricing — none of those pricing fields when `matched` is set |
| `update` | `listingId`, `item` (any of `pricePkn` (exact, wins over cents), `priceEurCents`, `condition`, `language`, `printing`, `firstEdition`, `signed`, `altered`, `location`), `channel?` | `{ confirmed: true, listingId, changed, listing }` — `listing` is one `listings[]` entry, after the change |
| `unlist` | `listingId`, `channel?` | `{ confirmed: true, listingId, changed }` |
| `sales` | `cursor?` | `{ orders: [order], sales: [{ channel, externalId, quantity, orderRef, lineId, occurredAt }], cursor, more }` — order events only; `sales` are the paid orders' lines, `externalId` being the listing id |
| `events` | `cursor?` | `{ events: [envelope], cursor, more }` — everything |

Rules worth knowing:

- **Batch pricing.** `list` may name a pricing group (`pricingGroupId`) or a
  strategy alone (`pricingStrategyId`), on the item or for the whole call;
  the item's choice wins, and a group wins over a strategy. An unknown id
  answers `400 pricing_group_unknown` / `pricing_strategy_unknown` and claims
  no key. With a group the new listing joins it (out of any other group);
  an item sent unpriced (`status: "paused"`, price 0) is priced right away by
  the strategy (docs/PRICING.md, "Pricer") and goes on sale when the strategy
  says so and a market comp exists, else it stays paused. An item sent with a
  price keeps it. A pricing failure never fails the `list`: the listing exists
  and the answer carries `pricingError`.
- **Stock is absolute.** `stock` sets the quantity; repeating the call changes
  nothing (`changed: false`). `0` pauses the listing, and stock returning to a
  listing that ran out puts it back on sale. A listing the seller paused with
  stock on it stays paused. A removed listing answers `409 listing_removed`.
- **`list` creates at most once per `idempotencyKey`.** A repeat returns the
  same `listingId` with `created: false`. If an earlier attempt died halfway
  the answer is `409 list_in_doubt`: read `listings` instead of retrying.
  `item` is the Card Rails inventory item: `identity.publicId` is the Pokoin
  card id (required), `price` is EUR (200 PKN per euro) or pass `pricePkn`,
  `quantity`, `condition`, `language`, `finish`/`printing`, explicit `firstEdition`, `signed`, `altered`, `location`. `priceEurCents` is also supported. An unpriced item must explicitly use `status: "paused"`; it cannot become an active zero-price sale. Apply `scripts/sql/118_unpriced_paused_inventory.sql` before deploying this support.
- **`update` changes only the fields the item carries.** Same mapping as
  `list`: `priceEurCents` converts to PKN (200 per euro), `condition` is
  canonicalized onto Pokoin's scale (`price_check::condition_key`: `PO`, `DMG`,
  `DAMAGED` → `Poor`, `M`, `NEAR MINT` → `NM`, `EX`, `LP` → `SP`, `GD` → `MP`,
  `HP`, `PLD` → `PL`, empty → `NM`), `language` upper-cases, `printing`
  (`Standard`, `Holo`, `Reverse Holo`,
  `First Edition`) sets `reverse`/`foilState`, `location` is trimmed to 64
  characters. Repeating the same update answers `changed: false` and writes
  nothing. `priceEurCents` of 0 or less is unpriced inventory: the listing is
  paused and no price is sent. Only live listings can be updated — active,
  paused or sold out; anything else answers `409 listing_removed`, and an
  unknown (or another seller's) listing answers `404 listing_not_found`.
- **`scan-settings` keeps the Card Rails spellings.** The same condition is
  answered as `PO`, not `Poor`: the batch defaults are written for Card Rails's
  validator, and only `list` and `update` canonicalize on the way in.
- **`unlist` takes a listing off the market.** It is the same write the
  seller UI's delete makes: status `inactive`, quantity 0, a `listing.destroy`
  event, and the CardTrader product (if any) is destroyed. Repeating the call
  answers `changed: false`. An unlisted listing disappears from `listings` and
  can no longer be updated — only re-listed by creating it again.
- **`externalKey`** on every `listings` entry (and in `update`'s `listing`) is
  the `idempotencyKey` of the `list` call that created the listing on this
  grant, verbatim (Card Rails sends `cardrails:<item id>`). It is null for listings the
  tool did not create, so a tool can match its inventory against Pokoin
  without keeping its own crosswalk.
- **`ctProductId`: one listing per CardTrader product.** A listing that is
  one of the seller's CardTrader products (the CardTrader import made it, or
  Pokoin linked or pushed it) names that product id in `listings`; else null.
  A tool that also holds the seller's CardTrader stock passes the product id
  as `item.ctProductId` on `list` (`cardtraderProductId` is accepted in its
  place, and `ctProductId` wins when the item carries both). It is read as
  digits: spaces around it are ignored and a number is read as its digits, so
  `456705610` and `"456705610"` are the same product. An id that is not up to
  20 digits, or is only zeros, is ignored: the item is listed as a new Pokoin
  listing of its own. When the seller's shelf already has that product,
  `list` creates nothing: it answers that listing with
  `created: false, matched: "cardtrader_product"` and binds the key to it
  (`409 ct_product_listed` if another key of this grant already is that
  listing). The key is bound as `matched` (166), and the pairing is recorded in
  `marketplace_cardtrader_product_links` with `origin = 'match'`; a `matched`
  key never makes the listing the connector's own — see
  [INVENTORY_ORIGIN.md](INVENTORY_ORIGIN.md). That listing keeps its own price, quantity and location, and the
  call's pricing asks nothing of it: the pricing checks do not run for a
  matched item, so an unknown `pricingGroupId` is not refused and the answer
  carries no pricing field. Already has means live — a listing that is active,
  paused or sold out, which is what 144 counts too; an unlisted or removed one
  is not matched, and the item becomes a new listing. Otherwise the new
  listing is stored as `ct:<product>`, so the CardTrader import adopts it
  instead of importing a second copy. The database enforces it
  (`scripts/sql/144_listing_external_identity.sql`): at most one live import
  per product, and never an import next to Pokoin's own listings of the same
  product. Another seller's listing of that product is never matched. Before
  2026-10-23 Card Rails listed a seller's CardTrader copies without it and
  every card was on sale twice.
- **`lastSoldMinEurCents`** is the lowest confirmed Pokoin sale price for
  that exact card version/printing (same blueprint, condition, language,
  reverse and first-edition state — never a graded slab, never mixed) over
  the last 30 days, from `cardtrader_sold_daily`. Absent, not zero, when
  nothing matching sold in that window.
- **`channel`** is `pokoin` or absent. `cardmarket` answers
  `409 cardmarket_unlinked`: Pokoin has no Cardmarket account link.
- Another seller's listing is `404`, exactly like one that does not exist.

## Events and webhooks

Every stock change and paid order of a seller with a live grant is appended to
`seller_api_events`. Each grant with a webhook URL gets it posted:

```http
POST <webhook url>
Content-Type: application/json
Signature: <base64 HMAC-SHA256 of the raw body, keyed with the grant's shared secret>
X-Pokoin-Event: order.create
X-Pokoin-Delivery: 4812

{"id":"order.create:ORDER","time":1760000000,"cause":"order.create",
 "object_class":"Order","object_id":"ORDER","mode":"live","data":{…}}
```

The envelope and the `Signature` header are CardTrader's, so a receiver that
already verifies CardTrader webhooks verifies these with the same code. Verify
over the **raw** body; re-serialized JSON does not match.

| cause | When | `data` |
| --- | --- | --- |
| `listing.create` | A listing is created | `listing_id`, `card_id`, `game`, `quantity`, `status`, `price_pkn`, `condition`, `language`, `name`, `set_name`, `collector_number`, `mutation` |
| `listing.update` | Quantity, price or status changed, sold out included | same |
| `listing.destroy` | The listing was removed | same |
| `order.create` | An order is paid | `id`, `code`, `state: "paid"`, `paid_at`, `currency`, `order_items: [{ id, listing_id, card_id, name, quantity, unit_price_pkn, condition, language }]` — this seller's lines only, never the buyer |
| `order.destroy` | The seller refunded the order | `id`, `code`, `state: "canceled"`, `cancelled_at` |
| `webhook.test` | The seller pressed **Send test** | `grant_id` |

Delivery: answer `2xx` within 10 seconds. Anything else is retried with
backoff (30 s, 2 min, 8 min, … up to 8 attempts over about two days).
Redirects are not followed. Events are kept 90 days.

**A webhook is a hint, not the record.** Read `sales` (or `events`) with the
last cursor on a timer, as with CardTrader's `GET /orders`. An event carries a
stable `id`; dedupe on it, since a retried webhook and a cursor read deliver
the same event twice. A tool's own `stock` call comes back as a
`listing.update` with the quantity it set, which is safe to apply.

Webhook URLs must be `https` on the default port to a named public host. IP
literals, credentials in the URL and local names are refused, and the request
is pinned to a public address resolved at delivery time.

## Operations

- Migration `115_seller_api_grants.sql` goes on the nezopt writer first. Until
  it is applied the routes answer `503 seller_api_disabled` and the listing
  outbox and order paths carry on unchanged.
- Migration `166_seller_api_key_binding.sql` (expand, writer) adds
  `seller_api_listing_keys.binding`. Apply it before this build: the origin read
  and `unlist-created` both filter on it, and it backfills the historical
  matched rows from the listings they point at.
- Shared secrets are encrypted with `CARDTRADER_TOKEN_ENCRYPTION_KEY`, the key
  the CardTrader integration already uses.
- `POKOIN_SELLER_WEBHOOK_WORKER=0` stops the delivery worker on an instance.
  Several instances share the queue (`for update skip locked`).
- A delivery that used its 8 attempts logs `seller_webhook_dead_letter`.
- End-to-end test: `pokoin-rust/crates/commerce/tests/seller_api_flow.rs`
  (needs `POKOIN_TEST_DATABASE_URL`; the header of the file has the command).
