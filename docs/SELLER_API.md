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
| Lifetime | 1 hour, refreshed by the app | Until the seller revokes it; a tool's own token also stops on its day |
| Can do | Everything the seller can | Read and set stock, list cards, read sales, set its webhook |
| Cannot do | — | Spend or move PKN, read buyers or addresses, change the account, create tokens |
| Stored as | Not stored | sha256 only; shown once at creation |

A grant is never accepted where a sign-in is required, and the reverse. It is
unrelated to the seller's CardTrader API token, which Pokoin only ever sends
to CardTrader.

Scopes: a grant created for Card Rails has `cardrails:stock`; any other app
gets `seller:stock`. A grant that a command line tool connected through
[Connecting a command line tool](TOOL_SIGN_IN.md) has `tool:read` or
`tool:sell`, and nothing else can be given that scope: a token created by hand
is `seller:stock` however it is named. A seller holds at most 10 live grants.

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

`GET /api/seller-api-grants` → `{ grants: [{ id, client, label, scope, tokenPrefix, webhookUrl, createdAt, lastUsedAt, batchDelivery, createdListingCount, access, expiresAt }] }`

`access` (`read`, `sell`) and `expiresAt` are set only on a token a command line
tool connected, and are `null` on every other grant: they are what tells a person
reading the page which tokens are limited ones. An expired token is listed until
it is revoked, and answers nothing.

`createdListingCount` is how many of the seller's live listings that token
created (`binding = 'created'` key, `source = pokoin_user_listing`, never pushed
to another market). It is what the profile panel shows next to the token and
what **Remove its listings** would take down.

`POST /api/seller-api-grants` with `{ action, … }`:

| action | Body | Result |
| --- | --- | --- |
| `create` | `client` (app name), `label`, `batch` | `{ grant, token, sharedSecret }` — the only time the token is returned. `batch: true` asks for the events to arrive in batches (see **Batched webhooks**); absent or not `true` it is one event per push, as it has always been |
| `revoke` | `id` | The token stops working at once; its undelivered webhooks are dropped |
| `webhook` | `id`, `url`, `batch` | Sets the webhook URL by hand (empty clears it) and, when `batch` is sent with it, the batched choice. `{ ok, webhookUrl, batchDelivery }` reports both back |
| `test` | `id` | Queues a `webhook.test` event for that grant |
| `unlist-created` | `id` | `{ ok: true, unlisted }` — takes off the shelf only the live listings that token created. Its CardTrader imports, Scan Desk batches, and any listing that carries a `ct:` id are never touched. The token may be live or already revoked; a repeat unlists 0. |

## A token that a tool connected

A `tool:read` or `tool:sell` grant is not created here: it is the answer of the
last poll of [Connecting a command line tool](TOOL_SIGN_IN.md), and `create`
makes neither of the two scopes. It differs from any other grant in three ways.

**Its actions are a list, not a scope word.** Everything a tool may ask for is
decided once, next to the dispatch, and an action that is not on the list is
refused before it is run:

| Scope | May ask for |
| --- | --- |
| `tool:read` | `connect`, `info`, `pricing-groups`, `price-quote`, `locations`, `listings`, `reconcile`, `sold-prices`, `sales`, `events` |
| `tool:sell` | those, plus `stock`, `list`, `update`, `unlist` |
| neither | `scan-settings`, `cm-undercut`, `pricing-strategy-save`, `pricing-strategy-delete`, `webhook` |

Anything else — the actions above, and an action Pokoin does not have at all — is
`403` with `code: "seller_api/wrong-scope"`, which is also the answer of the day a
new action is added: a tool is given what it asked for and nothing by default. A
tool token is refused by `POST /api/cardrails/connector`, which asks for a
`cardrails:stock` grant, and it has no webhook and no signing secret: its `connect`
answers `access` and `expiresAt` where another grant answers `webhookUrl` and
`sharedSecret`, and the `webhook` action is not its to ask.

**It stops on its own day.** Past `expiresAt`, the token is answered exactly as a
revoked one — `401` with `code: "seller_api/invalid-token"` — so a tool is never
told which of the two happened, and it holds no place of the seller's ten.

**It has a day of writes.** A `tool:sell` token may change the shop 500 times per
UTC day. The count is taken by one conditional update before the write runs, so two
writes that arrive together cannot both pass the cap, and a read never counts. The
501st change is refused with:

```json
{ "error": "This token made its writes for today.", "code": "seller_api/daily-limit", "retryAfterSeconds": 31276 }
```

and `Retry-After: 31276`, the seconds until midnight UTC, when the count starts
again. A `tool:read` token can make no write to be counted.

## Connector (the app, with its grant)

`POST /api/cardrails/connector` — `cardrails:stock` grants only. This is the
URL Card Rails is configured with (`POKOIN_CARDRAILS_CONNECTOR_URL`).

`POST /api/seller-api/v1` — any grant. Same body, same answers.

Header `Authorization: Bearer pkn_…`, JSON body `{ "action": … }`:

| action | Body | Answer |
| --- | --- | --- |
| `connect` / `info` | — | `{ scope, client, accountRef, accountName, cardmarketLinked: false, webhookUrl, sharedSecret, locations }`; a tool's own token answers `access` and `expiresAt` in place of the last two |
| `scan-settings` | — | `{ batchId, scanSettings }` — latest open (otherwise latest submitted) scan batch defaults, normalized for Card Rails; read-only and seller-scoped. Includes game, language, finish, condition, flags, quantity, merge policy and the exact location/stack/start position. Also `pricingGroupId` and `pricingStrategyId` (string or null, at most one set): the batch's pricing. |
| `pricing-groups` | — | `{ groups: [{ id, name, strategyId, strategyName, summary, autoDaily, listingCount }], strategies: [{ id, name, summary }] }` — the seller's pricing groups and named strategies, for a tool's pricing picker before a batch is loaded |
| `price-quote` | `items` (≤ 500, as `list`), `pricingGroupId?` / `pricingStrategyId?` (also per item) | `{ quotes: [{ itemId, strategyId, pricingGroupId, status, compPkn, askPkn, pricePkn, priceEurCents }], pknPerEurCent }`: what the pricer would price each row at; read-only. [pricer-cardrails-contract.md](pricer-cardrails-contract.md) |
| `pricing-strategy-save` / `pricing-strategy-delete` | `strategy` / `id` | `{ strategy, strategies }` / `{ strategies }`: the account's named strategies, with the Pricer's checks |
| `locations` | — | `{ locations: [{ label }] }` — storage locations on the seller's live stock |
| `webhook` | `url` | `{ webhookUrl, sharedSecret }` — like CardTrader's `PATCH /app` |
| `listings` | `cursor?`, `limit?` (≤ 500, without `ids`), `ids?` (≤ 200), `includeInactive?` (with `ids`) | `{ listings: [{ listingId, cardId, game, name, setName, collectorNumber, condition, language, quantity, status, revision, pricePkn, priceEurCents, reverse, firstEdition, signed, altered, foilState, location, updatedAt, lastSoldMinEurCents, externalKey, ctProductId }], cursor }`. `revision` is a whole number as text. With `ids`, the answer is exactly those listings of the seller, unpaged, plus `missing` and `hidden` (below), and `cursor` is `null`. |
| `reconcile` | `bucketBits?` (1–16, default 8), `bucket?` | `{ buckets: [{ b, n, fp }], total, horizon, bucketBits }`, or `{ bucket, bucketBits, members: [{ listingId, revision }], more }` when `bucket` is named — the comparison a tool makes against its own copy of the shelf, and the contents of the bucket that disagrees ([event-sync-spec.md 4.1](sync/event-sync-spec.md)). |
| `sold-prices` | `items` (≤ 500, id, identity.publicId, condition, language, printing, firstEdition) | `{ prices: [{ itemId, publicId, minEurCents, priceSource }], windowDays: 30 }`; exact sold facets first, CardTrader tile minimum if absent, null if neither exists |
| `stock` | `listingId`, `targetQuantity` (0–99), `channel?`, `ifRevision?` | `{ confirmed: true, listingId, quantity, status, changed, revision }` |
| `list` | `item`, `idempotencyKey`, `channel?`, `pricingGroupId?` / `pricingStrategyId?` (also per item) | `{ confirmed: true, listingId, stockMode: "absolute", created, matched?, revision }`, plus `pricingGroupId` / `pricingStrategyId`, `priced`, `pricePkn`, `status`, `pricingError?` when the call named pricing — none of those pricing fields when `matched` is set |
| `update` | `listingId`, `item` (any of `pricePkn` (exact, wins over cents), `priceEurCents`, `condition`, `language`, `printing`, `firstEdition`, `signed`, `altered`, `location`), `channel?`, `ifRevision?` | `{ confirmed: true, listingId, changed, revision, listing }` — `listing` is one `listings[]` entry, the row as this write committed it, and `revision` is its number |
| `unlist` | `listingId`, `channel?` | `{ confirmed: true, listingId, changed, revision }` |
| `sales` | `cursor?`, `limit?` (100, ≤ 500) | `{ orders: [order], sales: [{ channel, externalId, quantity, orderRef, lineId, occurredAt }], cursor, more, oldest, truncated, eventsBeforeGrant }` — order events only; `sales` are the paid orders' lines, `externalId` being the listing id |
| `events` | `cursor?`, `limit?` (100, ≤ 500) | `{ events: [envelope], cursor, more, oldest, truncated, eventsBeforeGrant }` — everything |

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
  digits: the six characters the event's rule trims are ignored around it, and a
  number is read as its digits, so `456705610` and `"456705610"` are the same
  product. The six are space, tab, newline, carriage return, form feed and
  vertical tab; no other space is a space here, so a value padded with a
  no-break space names no product — not in the listing, and not in the event
  that follows it, which is why the two agree on one list. An id that is not up
  to 20 digits, or is only zeros, is ignored: the item is listed as a new Pokoin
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
- **`revision` is the version of a copy.** Every listing row carries one. It comes from
  one sequence shared by every listing on Pokoin, so a write gives the row a **higher**
  number, never the *next* one, and the numbers of one seller's listings are not
  consecutive: a gap says nothing, and neither does the distance between two numbers. A
  write that moved none of the columns the number counts leaves it where it was — that
  includes a write that moved the listing's pricing group and answered `changed: true`,
  because a group is not part of the row. It is answered as a whole number in a
  JSON string — `"revision": "184"` — because a JSON number above 2^53 loses digits
  through a JavaScript reader. A tool keeps it with its copy of the listing.
- **What a reply's `revision` does not say.** Two traps:
  - `list` with `created: false` (a replayed `idempotencyKey`) and a `list` that answered
    `matched` name a listing whose **contents** the call never sent — only its id and its
    number. Read it with `listings` and `ids` before storing the number against a copy.
  - A write **without** `ifRevision` answers the number the row holds when its transaction
    committed, but
    another writer may have changed other fields of the row just before it, and this call
    neither knows nor tested that. So that number alone is no proof the tool's copy is
    whole. Keep it as the copy's version only when the write named `ifRevision` — then the
    row was tested against that number under the lock the write holds, and the row the
    answer describes is that row as this write committed it, the same row the number was
    read from — or take the whole `listing` that `update` answers. Otherwise wait for the listing
    event, or read the listing.
- **`ifRevision` names the copy a write replaces.** `stock` and `update` take it:
  the number the tool's copy stands at. Absent, the write is what it always was —
  no version is tested, so a row another writer moved still takes the change.
  Present, the write stands on that version or on nothing: a row that has moved
  answers `409` with code `revision_conflict`, and carries the row back in the
  `listings` shape so the tool can point its copy at it —
  `{ "error": …, "code": "revision_conflict", "meta": { "listing": { … } } }`.
  Nothing else happens: the row is untouched, no event is made, no push is
  queued, and nothing outside the row is asked. The number is tested before
  `update` reaches anything else — the pricing checks, the seller's groups and the
  CardTrader product are asked only once it holds — and again on the row read under
  `for update` inside the write's transaction. That second test is the one that
  decides: the row is held locked from it to the commit, so nothing can move it
  between the test and the write and the statement that sets the row needs no third
  test of the number. A whole number of 1 or more, as a number or as its text, is
  accepted; `0`, a negative, a fraction, a boolean, an object, an array and text
  that is no number answer `400`, and `"ifRevision": null` is the field not being
  there.
- **`missing` is gone; `hidden` is Pokoin's own doing.** `listings` with `ids`
  answers every id it was given, and an id lands in one of the three lists only:
  `listings` holds the ones that are this seller's and shown, `missing` every id
  that no row of this seller answers at all — shown or hidden — so it is a listing
  that is deleted, or never one, or another seller's, which has to read the same —
  and `hidden` the ids that are this seller's but off the market while
  `includeInactive` is not set. A tool treats `missing` as deleted, so a listing
  Pokoin only took off the market must never land in it: with `includeInactive:
  true` it comes back in `listings`, with the `status` that says which. At most 200
  ids, in any order, repeats allowed; more than 200, or an entry that is not one of
  the shapes below, is a `400`.
- **An id is asked as it is answered.** An entry of `ids` is the 36-character hyphenated
  uuid text, upper or lower case, and nothing else: braces, a `urn:uuid:` prefix, the
  32-character form without hyphens, and text padded with spaces are all `400`, as is an
  entry that is no text. Every answer gives the canonical **lower-case** text, so an id
  a tool holds in another form is compared after lowering it — a shape this action would
  have refused cannot be missed in its own answer.
- **`includeInactive` belongs to `ids`, and to nothing else.** A paged `listings` — the
  read without `ids` — never shows an inactive listing, whatever the caller sets. That is
  the read's oldest rule, and `reconcile` counting those copies is not a contradiction of
  it: a tool reaches an off-market copy through `reconcile`, whose buckets name it among
  their members, and then through `ids` with `includeInactive: true`.
- **`ids` is a comparison, not a page.** The answer carries `cursor` as `null`, because
  there is no second half to ask for; `limit` has no effect beside `ids` and no clamp
  bounds the answer, which is the whole list that was asked for, up to those 200. Without
  `ids` the read pages by `cursor` and `limit` as it always has.
- **Another seller's listing is `404`**, exactly like one that does not exist.

### Repairing a copy that fell behind

A tool that missed events — a webhook it never got, a laptop that was shut for a
week — compares its copy with Pokoin's shelf in four calls and fixes only what
differs. `reconcile` and `listings` are reads, so nothing is written until the
last step.

```text
1  POST { "action": "reconcile", "bucketBits": 8 }
   → { "buckets": [ { "b": 90, "n": 412, "fp": "-2531434180069103021" }, … ],
       "total": 1180, "horizon": [ "4271", "8812" ], "bucketBits": 8 }
   the tool folds its own copy the same way (spec 4.1) and finds the buckets whose
   `fp` differs from what it computes — here `90`. `horizon` is where Pokoin's log
   had finished when the digest was read, so a change after it is not a difference.
   Both halves are whole numbers in a JSON string, written in decimal, for the same
   reason `revision` is.

2  POST { "action": "reconcile", "bucketBits": 8, "bucket": 90 }
   → { "bucket": 90, "bucketBits": 8,
       "members": [ { "listingId": "5a000000-…", "revision": "7" }, … ],
       "more": false }
   the ids of that shelf, in id order, at most 5,000 of them: `more` says the bucket
   holds a page more and the tool narrows it with a wider `bucketBits`. Off-market
   copies are among them, which is how a tool reaches one the paged read keeps back.

3  POST { "action": "listings", "ids": [ "5a000000-…", … ], "includeInactive": true }
   → { "listings": [ … ], "missing": [ … ], "hidden": [ … ] }
   the rows it named, with the fields and the `revision` to store. A member whose
   `revision` has moved past what step 2 read changed after the horizon: it is not a
   difference to repair, the tool takes the row as it stands now and the next
   comparison is the one that sees it. Above the horizon is the only direction waiting
   works in: a change made while the account held no live token is counted into the
   digest and written into no event of the log, so it sits below every horizon this
   answer can name and no later cycle catches up with it. A mismatch at or below the
   horizon is repaired here, and a tool that has just connected compares before it
   starts deferring anything.

4  the tool brings its own copy up to Pokoin's, and writes nothing back:
   store every `listings[]` row of step 3 over the copy it matches, keeping its
   `revision`, drop every id of `missing`, and mark every id of `hidden` off the
   market. Pokoin is ahead of the copy where the two disagree, so an old copy is
   never pushed over a row.

   A change the tool made and has not sent yet is the one thing that does go back:
   send it as `update` naming `ifRevision` of the row it now holds, so a shelf that
   moved mid-repair answers `409 revision_conflict` instead of being written over —
   the `listing` that refusal carries becomes the copy, and the change is applied
   again on top of it.
```

The comparison costs one request for the whole shelf plus one page per bucket that
disagrees, whatever the size of the shelf. Step 4 touches only the tool's own store,
so it is safe to repeat whenever the two disagree again; the write it can lead to
names a version, and a version that no longer holds changes nothing.

## Events and webhooks

Every stock change and paid order of a seller with a live grant is appended to
`seller_api_events`. Each grant with a webhook URL gets it posted:

```http
POST <webhook url>
Content-Type: application/json
User-Agent: Pokoin-Webhooks/1
Signature: <base64 HMAC-SHA256 of the raw body, keyed with the grant's shared secret>
X-Pokoin-Event: order.create
X-Pokoin-Delivery: 4812
X-Pokoin-Timestamp: 1760000042
X-Pokoin-Signature: <base64 HMAC-SHA256 of "1760000042.<raw body>", same secret>

{"id":"order.create:ORDER","time":1760000000,"cause":"order.create",
 "object_class":"Order","object_id":"ORDER","mode":"live","data":{…}}
```

The envelope and the `Signature` header are CardTrader's, so a receiver that
already verifies CardTrader webhooks verifies these with the same code. Verify
over the **raw** body; re-serialized JSON does not match.

`X-Pokoin-Timestamp` and `X-Pokoin-Signature` are on every push of the present
application, single event or batch — a token that never asked for batches gets them
too, and a push sent by an earlier build carried `Signature` alone. The timestamp is
the unix second of **this attempt**, not the moment the event was written: a retry
re-signs the stored body as it goes out, so an event that has waited a week arrives
with a stamp of its own. The signature is the same key over `"<timestamp>.<raw
body>"`. A receiver accepts a push when both signatures verify over the bytes it got
and `X-Pokoin-Timestamp` is within 300 seconds of its own clock; either header alone is
not enough, and a receiver that is holding two secrets — the current one and the one
before it, which is what a rotation looks like from its side — accepts a push signed
with either.

| cause | When | `data` |
| --- | --- | --- |
| `listing.create` | A listing is created, a row created already `inactive` included: it is a new listing, not a removal | the after-image of the row: `listing_id`, `revision`, `transaction`, `occurred_at`, `card_id`, `game`, `name`, `set_name`, `collector_number`, `quantity`, `status`, `price_pkn`, `price_eur_cents`, `condition`, `language`, `reverse`, `first_edition`, `signed`, `altered`, `foil_state`, `variant_state`, `sealed`, `graded`, `location`, `ct_product_id`, `source_listing_id`, `deleted`, `mutation`, `cause_detail` |
| `listing.update` | A column the log watches changed — quantity, price, status, condition, language, location, a flag, the card it names, the source id; sold out included | same, after the change |
| `listing.destroy` | The listing was removed, or switched to `inactive` | same, the row as it stood; `deleted` is `true` only when the row is gone, so an `inactive` listing is a destroy with `deleted: false` |
| `order.create` | An order is paid | `id`, `code`, `state: "paid"`, `paid_at`, `currency`, `order_items: [{ id, listing_id, card_id, name, quantity, unit_price_pkn, condition, language }]` — this seller's lines only, never the buyer |
| `order.destroy` | The seller refunded the order | `id`, `code`, `state: "canceled"`, `cancelled_at` |
| `webhook.test` | The seller pressed **Send test** | `grant_id` |

A listing event's `id` is `listing:<listing id>:<revision>`, so the same change
delivered twice is one event. `revision` is the listing's change number: a write
that moves a watched column takes a higher one, a delete takes one of its own, and
an event at or below the number a tool already applied changes nothing — so
reordering needs no rule beyond keeping the higher number. The cursor is made of
another pair: `transaction` and the id of the log row that holds the event, never
`revision`. `quantity`, `price_pkn`, `price_eur_cents` and `revision` are numbers,
the rest is text, and a price that is no number at all reads `0`. `ct_product_id`
is the CardTrader product the listing stands on — the `ct:` half of
`source_listing_id`, else the seller's product link — and `null` when neither names
one. A link row of another seller is the one case where the product an event names
is not one this seller's listings hold: a tool reads a product it cannot find among
its own listings as one it was never told about, never as one that was removed. A
product link that changes what a listing stands on is a change of that listing: it
takes a higher `revision` and arrives as its own event, one for each listing the
link moved onto or off a product. The exception is a listing whose own `ct:` half
names a product: its events name that product whatever the link row holds, so
writing, moving or removing that listing's link row writes no event.
`cause_detail` is empty for a listing event.

For one release the log also holds listing events written by the queue worker rather than by the
database rule: their `id` names the queue row (`listing:<queue row>`) and their `data` is the shorter
set, with no `revision`, no `deleted` and no facets. Treat one as a hint that the listing changed and
read `listings`; the numbered events are the ones a tool can apply without asking.

### Batched webhooks

A grant that asked for `batch` is pushed up to 100 events at a time instead of one:

```http
POST <webhook url>
Content-Type: application/json
User-Agent: Pokoin-Webhooks/1
Signature: <base64 HMAC-SHA256 of the raw body, keyed with the grant's shared secret>
X-Pokoin-Event: listing.update
X-Pokoin-Delivery: 4812
X-Pokoin-Timestamp: 1760000042
X-Pokoin-Signature: <base64 HMAC-SHA256 of "1760000042.<raw body>", same secret>

{"events":[{"id":"listing:…:41","time":1760000000,"cause":"listing.update",…},
          {"id":"listing:…:42","time":1760000001,"cause":"listing.update",…}],
 "settledThrough":["25039","91880"],"batch":true}
```

Nothing about the request changes: both signatures are taken over the whole raw
body as it stands, and `X-Pokoin-Event` and `X-Pokoin-Delivery` name the **first** event of
the batch, so a receiver can match a push to a row it is holding without opening it. Each
event inside `events` is the envelope above, byte for byte as it was logged — a batch is
those bytes with commas between them, not a re-serialization of them.

- **Apply an event by its `revision`.** Take it when the number is higher than the one you hold
  for that listing, and drop it when it is not. That is the whole rule, and it is what makes the
  ordering questions below into non-questions: an event that arrives twice, or late, or after the
  change it describes was overtaken, is answered by the number it carries.
- Order is promised **inside** one push and nowhere else: the events of a batch are in log order,
  oldest position first. Across pushes there is no such promise. Changes of quantity, status and
  deletion of a grant go ahead of price changes, so a bulk repricing never carries a sold-out
  announcement to the back of a queue — which also means a stock change can arrive before a price
  change that was written first. A refused batch is chosen again when it is retried, so the repeat
  can carry events the push that failed did not: whatever else is due at that moment joins it.
- A batch is all or nothing: answer `2xx` and every event of it is delivered; answer
  anything else, or nothing within 10 seconds, and none of it is — the same rows are
  pushed together again, as a new choice of what is due.
- `batch: true` is how a receiver tells the shape apart. One that does not want it sets
  `batch` back to `false` with `webhook`: the events it owes then arrive one at a time.
  That choice is about the body and nothing else. What goes first is the queue's rule and
  not the batch's, so a token of single events still has its stock, status and deletion
  changes sent ahead of its price changes. And the wait a token stands down for after a
  push that did not answer is counted on the token, batched or not, so a dead endpoint
  holds up its own webhook and nobody else's.
- `settledThrough` is a position a tool **may store as its cursor**, once it has read the log to
  its end one time: everything at or below it was accepted by this token, by a `2xx` or by a
  cursor read. It is held below anything still owed, so a gap keeps it where the gap is, and a
  grant with nothing accepted yet gets `["0","0"]`. Never replace a stored cursor with a lower
  one: a batch whose `settledThrough` stands behind the cursor the tool holds is applied, and
  answered `2xx`, with the cursor left where it was. Reading the log is what closes a row a push
  gave up on, so a tool reads with that cursor at these moments — at start, after an outage, and
  when `settledThrough` has not moved for ten minutes while batches keep arriving. Not once per
  batch.
- There is a fourth moment, and it is the one a tool cannot see coming from a batch: **each time
  the token's webhook URL is set, first or again, read the log to its end once with your own
  cursor before you take a `settledThrough` as a cursor.** While a token had no URL its events
  were never owed a push, and the position says nothing about rows no push ever carried — so the
  first batch after a URL arrives can name a position the tool holds nothing of. A read covers
  them, because it reads the log and not the queue.

### The cursor of `events` and `sales`

`cursor` is the pair `["<transaction>", "<id>"]`: the position of the last event the
read gave. Send that pair back for the next page. Nothing, `0`, or `["0","0"]`
starts at the beginning of the log, and a bare whole number is still taken — it
means the id of the last event read and is resolved to that row's position. Both
halves are the database's, not a timestamp and not comparable across databases, so
store what came back and send it back unchanged. An array that is no pair — not two
parts, a first half that is not the digits of a transaction, a second that is no whole
number — answers `400`; a bare value that is text and no number is none of those and
starts at the beginning, as it did before the pair existed.

- `more` is `true` when the log holds rows past this page; ask again until it is
  `false`, then wait for the webhook or the next timer. It says nothing else.
- `truncated: true` means this answer is not the whole story: read `listings` in
  full, then go on from the `cursor` of this answer. A first read of a log that holds
  events says it, and that is normal — the log may hold rows this reader never saw.
  `oldest` names the first position the log still holds; it is information, not
  somewhere to resume from, since the cursor already stands past every row the answer
  read. A cursor from another cluster is `truncated` too, which is what a restore of
  our database answers: every tool starts over and reads `listings` once. Such an
  answer brings no rows and gives `["0","0"]` as its cursor — `more` is `true` when
  this log holds anything — so the read after it starts at the beginning here. When the
  retention (90 days) has taken every event of this seller, `oldest` is `null`: the
  answer is empty and `truncated` is `false`, and a tool that was away that long reads
  `listings` in full anyway. For `sales` the flag says orders are missing, and
  `listings` brings no order back: a tool that reads only `sales` checks its orders in
  Pokoin for the time it was away.
- A row whose body cannot be read is passed, not held at: the answer gives the good
  rows around it, its cursor stands past the broken one, and it says `truncated`, so
  the full read of `listings` covers the event that was not delivered.
- `eventsBeforeGrant` is `true` on a first read of a log that holds events. The log
  holds nothing from before the seller's first grant, so read `listings` once to
  start.
- An event whose writing transaction has not finished is held back to a later page
  rather than half-read, so nothing is skipped and no page has to be taken back: a
  long import cannot strand its own rows behind a small edit that commits first.
- `limit` is rows per read, 1 to 500, 100 by default.

Delivery: answer `2xx` within 10 seconds. Each event keeps its own attempt count and its
own wait — 30 s, 2 min, 8 min, … up to 8 attempts over about two days — and a grant is asked
again as soon as it answers. A grant that does not answer stands down, its next try 30 s
away, then four times as long each time, to a ceiling of 5 minutes, so a dead endpoint holds
up its own webhook and nobody else's. Two processes can be pushing for one token at the same
instant — the queue is shared, and a claim takes only the rows no other claim is holding — so
the events of one seller can arrive in two requests at the same time. The two never carry the
same row, and the `revision` an event names is what settles which of their changes is the
later state. Redirects are not followed.

- A `2xx` closes every event of that push, and so does a cursor read of the same events:
  a read is an acceptance. A retried webhook and a cursor read of one event are the same
  delivery, and `dedupe` on the event's `id` either way.
- A row whose stored body cannot be read is left out of a push rather than guessed at: it
  gets no further attempts, the reason is written where the `events` read of the same row
  reports it, and the rest of the grant goes on without it. Such an event is still in the
  log and still readable with a cursor, so the fix is a read of `listings`.
- Events are kept 90 days: an event goes when every grant of it is done with it — received,
  or given up on — and one a live grant still owes stays in the log however old it is. A
  grant that was revoked, or whose URL was cleared, is done with its rows; give the URL
  back before the 90 days are up and they are pushed.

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
