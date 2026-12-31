# Listing event sync — specification

Status: decided and normative, and public. It states the contract and the design as they will be, as wanted behaviour. The
write-path inventory, the live numbers and every path in the first consumer's repository live in that consumer's private
notes, which are not public and carry no contract.

Terms: **listing** = a row of `public.marketplace_user_listings`. **Event** = a row of `public.seller_api_events`.
**Grant** = a seller-approved connector credential (`seller_api_grants`, `scripts/sql/115_seller_api_grants.sql:7-20`).
**Consumer** = the tool holding a grant. **Position** = an event row's `(transaction, id)`. **Push** = a webhook post from
Pokoin; **read** = a connector call to it. Kept from `docs/SELLER_API.md:205-208`: a push is a hint, the cursor read is
the record, and nothing below lets a push be the only copy of a change.

---

## 1. The event

### 1.1 Shape

One event per listing change, carrying the after-image. `cause` has three values and no per-field causes: a consumer
applies by `revision`, never by field.

```
cause: listing.create | listing.update | listing.destroy
envelope: { id, time, cause, object_class: "Listing", object_id, mode, data }
data: {
  listing_id, revision, transaction, occurred_at,
  card_id, game, name, set_name, collector_number,
  quantity, status, price_pkn, price_eur_cents,
  condition, language, reverse, first_edition, signed, altered, foil_state, variant_state,
  sealed, graded, location, ct_product_id, source_listing_id, deleted,
  mutation, cause_detail
}
```

- `listing_id`: the lower-case 36-character uuid text (hex, hyphens at 8-4-4-4-12), stored verbatim — section 4's
  fingerprint is defined on exactly that text.
- `transaction`: the writing transaction's `xid8` as text, from `pg_current_xact_id()`; needed to order events across two
  listings, where one listing needs `revision` alone.
- `occurred_at`: `now()` — the **start of the writing transaction**, not its commit, so a transaction that waited on a row
  lock reports the instant it began. No rule below orders anything by wall clock.
- `deleted`: which kind of `listing.destroy` it is — `true` when the row no longer exists, `false` when it is sold out or
  inactive and still on the books; `false` on a create or update. Set by 5.2's branch alone; it decides 4.1's digest
  membership and 4.2's outcome.
- `price_pkn`: the price — `numeric`, holds fractions, so the body is built in SQL with `jsonb_build_object` and never
  passes through a float: the emitted `pricePkn` equals the stored decimal. `price_eur_cents`
  (`round(price_pkn / <pkn-per-eur-cent>)::bigint`) is display only.
- `name`, `set_name`, `collector_number`, `card_id`: catalog text **as of the write** — a later correction produces no
  event and invalidates none, and 4.3's weekly read refreshes them.
- `ct_product_id`: the CardTrader product the copy sits on, or null — the `ct:` prefix of `source_listing_id`, else its row
  in `marketplace_cardtrader_product_links`, the fallback `listing_ct_product` uses
  (`handlers/seller_api.rs:506-515`). 5.2's trigger therefore reads the link table, so an event never names a product
  different from `listings`. The one case where the two can differ is a link row of another seller, because that read
  names no seller: such a row can name a product this seller's `listings` does not hold, and a reader treats a product it
  cannot find there as unchanged, never as removed. Several listings may share one product id by design
  (`crates/external/src/cardtrader/group.rs`; uniqueness dropped at `scripts/sql/133_cardtrader_grouped_products.sql:13`),
  so no consumer may assume one row per product.
- `mutation`, `cause_detail`: the outbox vocabulary (`listing_sync.rs:117-143`) repeated for logging only.

### 1.2 revision

`marketplace_user_listings.revision bigint not null`, from `create sequence marketplace_listing_revision_seq`, set
by a `before insert or update` trigger.

- **An insert always takes a number:** a new listing is a change and no guard applies.
- **An update takes one only when a synced column changed**, tested with `is distinct from` over the set below;
  otherwise `revision` is left alone and nothing is emitted, so a bulk `updated_at` bump produces no event per row.
- **A revision the statement raised is kept; a statement that lowers it is an error.** With `NEW.revision >
  OLD.revision` the `before` trigger accepts that number instead of drawing a second — how 5.3's link trigger buys an
  event. With `NEW.revision < OLD.revision` it **raises**, failing the statement: a writer holding an old number is a bug
  to be found, not quietly corrected. Equal is left alone.
- **A delete takes a new number:** the `after delete` branch draws `nextval` itself and uses it in the event key and in
  `data.revision`, so a delete never collides with the update before it nor is swallowed by 1.3's key.
- Higher `revision` always wins; per listing it is never reused, and a relist is a new `listing_id` and so new. 5.2's
  event follows a number that **moved**, whoever moved it.

Synced set — 17 columns:

```
quantity_available, status, price_pkn, location, card_id, marketplace_game, condition, language,
reverse, first_edition, signed, altered, foil_state, variant_state, sealed, graded, source_listing_id
```

Widening the set needs a renumber of every row and a new fingerprint baseline (4.5).

**The number follows commit order for one listing.** A `before update` row trigger runs after the row lock is taken —
`GetTupleForTrigger` locks the tuple before firing the trigger — so two sessions on one listing are serialised before
either draws `nextval`, and the later commit cannot hold a lower `revision`. Every rule in section 2 rests on this; P1's
first test proves it.

### 1.3 Keys and idempotency

- Event key `listing:{listing_id}:{revision}`, unique per seller (`seller_api_events_event_key`,
  `115_seller_api_grants.sql:41-42`): no two writes to one listing share a key, and a replayed write that changed
  nothing produces none.
- Delivery dedupe `(grant_id, event_pk)`, unique (`seller_webhook_deliveries_event_key`, `115:62-63`).

### 1.4 Delivery headers

```
content-type: application/json
user-agent: Pokoin-Webhooks/1
signature: base64 HMAC-SHA256 over the exact raw body, keyed with the grant's shared secret
x-pokoin-event: <cause>
x-pokoin-delivery: <delivery row id>
X-Pokoin-Timestamp: <unix seconds of this attempt>
X-Pokoin-Signature: base64 HMAC-SHA256 over "<timestamp>.<raw body>", same key
```

`signature` is the existing header and format (`seller_api.rs:232-238`, sent at `:540`), unchanged, so a receiver built
to `docs/SELLER_API.md:178,186` verifies it as it stands. A consumer accepts a push when `X-Pokoin-Signature` verifies,
`abs(now − X-Pokoin-Timestamp) ≤ 300` seconds, and `signature` verifies. It accepts its two most recent secrets during a
rotation, one otherwise; rotation is a second grant at the same endpoint (`MAX_GRANTS = 10`, `seller_api.rs:33`), both
receiving the same events, then a revoke of the first. The timestamp is the **attempt**'s: a retry re-signs the stored body
at send time (verbatim, `seller_api.rs:574`), so an old event can carry a fresh timestamp.

### 1.5 Not in an event

`photo_urls`, `seller_country`, `card_image_url`, `seller_name`, `seller_reputation_label`, `seller_comment`,
`shipping_available`, `reserve_available`, `nft_available`, `grading_company`, `grade`, `certification_id` (excluded
from 1.2's set on purpose); `externalKey` (grant-scoped while the log is seller-scoped, `115:71-77`: read it from
`listings`); `lastSoldMinEurCents` and the pricing-group fields (read-time joins), refreshed by the consumer itself.

---

## 2. Consumer rules

Per copy a consumer holds `listing_id`, `revision` and the mirrored fields of 1.1; per grant, one cursor; and one
`seen` row for every listing it has ever been told about (4.2).

### 2.1 Apply

```
apply only if event.revision > stored.revision
```

`quantity` is absolute, not a delta, so one apply recovers any number of missed states; never apply a delta.

- **Copy not on an external product** (`ct_product_id` null): write the after-image.
- **Copy on an external product whose quantity that platform owns**: keep that platform's ownership rule — write the
  non-quantity fields from the event and turn the quantity difference into a local stock ledger entry instead of
  overwriting a number the other storefront holds. Ownership is the consumer's rule for that product, not the event's.

Never route an apply through a snapshot-mapping function: it discards exactly the interesting rows (quantity below one,
statuses outside a small set). A sold-out listing is applied and recorded in `seen` even when no live row is kept.

### 2.2 Duplicate and reordering

A duplicate, or an event at or below the stored `revision`: answer `2xx`, change nothing. Reordering needs no rule
beyond "higher revision wins" — a consumer back from an outage applies the newest event without collecting the
intervening ones. No chaining, no "previous revision must match". A gap shows as a stalled cursor, not as a comparison
of batch positions.

### 2.3 Batched push

One push carries up to 100 due events for one grant; `signature` covers the whole batch body.

```
{ "events": [ <envelope>, … up to 100 ], "settledThrough": ["<transaction>","<id>"], "batch": true }
```

- **Batch per grant:** each has its own cursor, secret and endpoint, so three grants mean three pushes.
- **Never wait to fill a batch:** the claim takes what is already due, so one pending event is a one-event push and a
  sale pays no batching delay.
- **All or nothing per push:** rows are marked delivered only on a `2xx`; otherwise each keeps its own attempt count and
  backoff, so a batch retries as a batch — safe because an apply is idempotent.
- **Opt-in per grant**, `batch_delivery`, set at creation (`seller_api.rs:202`) or through the `webhook` action
  (`handlers/seller_api.rs:1952-1955`). Off, the grant gets a single-event body.
- **Events within a batch are in position order.** Nothing else depends on order across events.

### 2.4 settledThrough, and the cursor

`settledThrough` is the highest position for which, once this batch is accepted, every event at or below it for this
grant has been accepted by this grant **and** is below the visible horizon:

```
settledThrough = greatest p with p.transaction < pg_snapshot_xmin(pg_current_snapshot())
                 and no delivery row of this grant at or below p still awaiting acceptance
                 — pending, backed off, or exhausted — and not accepted by read (3.3)
```

- **A push takes due events at once and never consults the horizon:** the horizon decides only what the cursor *read* may
  promise.
- **The cursor never goes down.** An apply moves it forward only; a batch whose `settledThrough` is behind the stored
  cursor is applied and answered `2xx` with the cursor left where it was.
- **A cursor read closes what it covers, so a delivery that gave up cannot stall a grant for ever.** A read at cursor C
  asserts that the consumer holds every event up to C, so Pokoin marks that grant's open or exhausted deliveries at or
  below C `accepted by read` (3.3, 5.4): they stop counting as awaiting acceptance, and the next batch's
  `settledThrough` moves past them.
- **A token that had no webhook URL for a while has a hole the position cannot see.** A delivery row is written only
  for a grant that has a URL, so the events of the window in which it had none were never owed a push and never
  entered `settledThrough`'s view: the first batch after a URL comes back can promise a position the tool holds
  nothing of. **Each time a URL is set, first or again, the tool reads the log to its end once with its own cursor**
  — the read of 3.3, which reaches those events because it reads the log and not the queue — **before it takes a
  `settledThrough` as a cursor.** A cursor it already holds is never moved back.
- The consumer applies by `revision` and stores `settledThrough` as its cursor, never a batch's last position.
- It issues a cursor read at these moments: at start, after an outage, when `settledThrough` has not moved for 10
  minutes while batches keep arriving, and — the one no batch can warn about — whenever the grant's webhook URL is set,
  first or again (the bullet above). Never per batch.

### 2.5 Order of pushing

- **Grants take turns, one batch each**, so a grant with thousands of queued price changes never holds the worker while a
  grant with one sale waits behind it.
- **Within a grant, stock and status events first**, decided by the event's `mutation` word and stored on the delivery
  row as `rank` (5.4): `LISTING_PRICE_CHANGED` and `LISTING_UPDATED` — the two words a reprice storm writes — take rank
  1, everything else 0, so a sale, a delete and a status change are claimed ahead of a wall of repricings. No claim
  parses a body to find this out.
- **Rows are chosen by position, and so is the body.** Choosing a row orders the queue by `rank`, then `available_at`,
  then the row's `id` — 5.4's urgency, then the row that has waited longest, then a stable tie: the order the pending
  index of 182 holds, so the claim is a walk and not a sort. The events inside the batch are then read back in *log*
  position (`transaction`, `id`), which is what 2.3 sends and what 2.4 measures `settledThrough` against. The two orders
  are not the same thing and the wording for both is "position": rows are picked by queue position, and the batch is
  sorted by log position.
- **A failing endpoint is skipped until its next attempt** and never blocks another grant. The wait is on the grant —
  30 s, times four each failure, capped at 5 min — while the row keeps its own attempt count and its own, longer backoff.
- **The idle wait starts at 250 ms and doubles to 2 s.** 250 ms is the listing outbox worker's value
  (`listing_sync.rs:1125`), taken over by `IDLE_WAIT`; `IDLE_WAIT_MAX` is the ceiling, and `idle_after(misses)` is the
  whole rule. The first claim that finds nothing waits 250 ms, every empty turn after it doubles that, and a claim that
  took a batch or a push that came back sets it back to 250 ms. An empty queue is otherwise asked eight times a second
  from each of two hosts. The wait is a ceiling and not a pace: a finished push wakes the loop at once, so a grant of
  single events is worked through without a wait inserted between its answers, and the most a change waits while the
  queue has read empty is 2 s, which leaves the 5 s target below room for the push itself.

Target (measured and alerted in section 8): a sale applied in under 5 s p99, including while 12,000 price changes wait
behind it.

### 2.6 Tombstones, relist

`listing.destroy` means the listing is no longer buyable, and `data.deleted` says which kind (1.1). A `false` destroy —
`sold_out` or `inactive` — sets quantity 0, marks the copy unlisted and **keeps the row**, so it stays in both digests
(4.1). A `true` destroy means the row is gone: the consumer moves its `seen` row to outcome `deleted`, and **both sides
leave the digest at once**, in the same cycle (4.1, 4.2).

The consumer never deletes its own copy of a customer's listing, and keeps the `seen` row: its final `revision` refuses a
late event for a listing that no longer exists (2.2). A delete plus a re-create gives a new `listing_id`, so the consumer
matches `externalKey` (from `listings`) and reunites the two rows; no key matches → a new copy.

### 2.7 Unlink, relink, group join and leave

`source_listing_id` is synced, so a link or unlink written through that column moves `revision` and arrives as an
ordinary event. `ct_product_id` is the other half of 1.1's fallback and is not a listing column, so it cannot move the
number by itself: 5.3's trigger raises it and 5.2's trigger writes the one event that follows. It raises a listing
**only when the link write changes the product that this listing's event would carry**: the product read before the
statement and the one read after it must differ, and the listing's own `ct:` prefix must name no product. A listing
whose prefix names one is raised by no link write at all — its event already says that product whatever the link row
holds — so an import that writes the listing and then its link stays one event, not two.
A group leave rewrites **only the leaving copy** (`LEAVE_GROUP_SQL`, `listing_sync.rs:624`), touches no remaining member,
and moves or drops the product-link row (`HAND_OVER_LINK_SQL`, `listing_sync.rs:627-629`; `DROP_LEFT_LINK_SQL`, `:630`)
— which is what 5.3 turns into the leaver's last event, the one naming no product. The member the link passes to is
raised by nothing: that statement picks its recipient by `source_listing_id = 'ct:' || ct_product_id`, so the recipient's
own prefix names the product it is receiving. Membership is derived per listing, so an event for one member says nothing
about its siblings: a consumer recomputes grouping from the events it holds.

### 2.8 A local change that has not been pushed

A copy with an unsent local edit that receives an event: store the event's `revision` as the new base, keep the local
edit, push it with `ifRevision` (6.2). Never overwrite an unsent change with an incoming event, and never drop it
silently. A quantity above what a listing accepts is refused and shown to the person, never cut to the limit
(`0..=99`, `handlers/seller_api.rs:693-694`).

### 2.9 Sold on Pokoin and on the other storefront

When both sides sell the last copy before either hears, the outcome is a person's decision, not a machine's:

- the CardTrader order is kept as a channel order (`channel_orders`, `channel = 'cardtrader'`; that table is read
  channel-scoped only — `channel_sync.rs:913,1111,1559,1562` — so a CardTrader row is inert for the TCGplayer box),
- the copy is marked `oversold`,
- while the mark is open the reconcile must not put the copy back on sale, and no order is cancelled or refunded
  automatically,
- the seller sees both orders and picks which to cancel; clearing the mark is a seller action that unmarks and
  renumbers.

### 2.10 Receiver and snapshot reader

While events are live for an account, the consumer's periodic full read is **compare-only**: it reports differences and
writes nothing. Receiver and reader take the same per-account lock, so an event and a snapshot cannot interleave into one
copy's row. Normative for every consumer.

---

## 3. Cursor and gap repair

### 3.1 A position, not an id

`seller_api_events.id` is a global `bigserial` (`115:34`): one sequence for all sellers, drawn at insert, before the
writing transaction commits. Ids are not in commit order and have holes for one seller by construction, so a per-seller id stream can neither order nor
prove completeness; each row also carries `transaction xid8`, and the cursor is the pair.

```
alter table public.seller_api_events
  add column transaction xid8 not null default pg_current_xact_id();
create index if not exists seller_api_events_seller_tx_idx
  on public.seller_api_events (seller_uid, transaction, id);
```

### 3.2 The read

```
select transaction, id, cause, body
from public.seller_api_events
where seller_uid = $1
  and (transaction, id) > ($2, $3)
  and transaction < pg_snapshot_xmin(pg_current_snapshot())
order by transaction, id limit 100
```

`pg_snapshot_xmin(pg_current_snapshot())` is the lowest transaction id that might still be in progress, so every
`xid8` below it is finished.

- **The horizon filter is a prefix in sort order:** every returned row has a `transaction` below it, so a row held back
  sorts *after* everything returned and the cursor may advance to the last returned pair without stranding anything.
  Ordering by `id` alone leaves that false.
- **`id` is a tiebreaker, not an ordering.** One transaction can log several events — the windowed group take updates
  several listings in one statement (`crates/external/src/cardtrader/group.rs:150-178`) — sharing one `transaction`;
  `(transaction, id)` is total and matches write order inside it.
- The read runs on the write pool, as `events` does now (`handlers/seller_api.rs:1903`), so replica lag never causes a
  hole.

### 3.3 The `events` action

```
{"action":"events","cursor":["<transaction>","<id>"],"limit?":100}
→ { "events":[envelope], "cursor":["<transaction>","<id>"], "more":bool,
    "oldest":["<transaction>","<id>"], "truncated":bool, "eventsBeforeGrant":bool }
```

- `cursor` is the pair. A bare integer cursor is resolved through
  `select transaction from seller_api_events where id = $n`; a pruned one answers `truncated: true`.
- `more` comes from a `limit + 1` fetch, never a full-page test (`event_page` in `seller_api.rs`).
- `truncated` is true when the cursor is below `oldest`, which distinguishes the end of retention from "nothing changed":
  one full read of `listings`, then on from the `cursor` of that answer. `oldest` is information, not somewhere to
  resume from — the cursor already stands past every row the answer read. Once the prune has taken every event of the
  seller there is no `oldest` left to stand below: the answer is empty and `truncated` is false, and a consumer away
  past the retention window reads `listings` in full anyway.
- `eventsBeforeGrant` is true when the cursor is the initial `0` and the seller has events: a consumer that connected
  after the changes pulls first, because the log holds nothing from before the grant.
- **A read is an acceptance for that grant** (2.4): Pokoin stores the cursor an `events` read asked from and closes this
  grant's open and exhausted deliveries at or below it as `accepted by read` (`delivered_via`, 5.4); events above keep
  their state and backoff.
- A row whose body fails to parse is **skipped past**: the cursor moves past it, the row is not emitted, the read
  logs it at `error` with the position it could not read, and the answer says `truncated: true`, which is what sends the
  consumer to a full read of `listings` (`handlers/seller_api.rs`, `events`). Held at such a row the reader would come
  back to it forever and never see what stands behind it.
- The same rules apply to `sales`, which shares `events` with the event read and only sets `orders_only`
  (`handlers/seller_api.rs`).

### 3.4 Retention, prune, and the horizon's cost

- Events are deleted only when **terminal**: delivered, or exhausted past the window, or open on a grant that will never
  be pushed to again — revoked, or with no webhook URL — once that row is past the window too. An undelivered event of a
  live grant is never deleted, however old it is; `seller_webhook_deliveries.event_pk` cascades from the event row
  (`115:52`), so the delete checks delivery state first. A row of a grant whose URL was cleared is terminal because
  nothing can claim it; set the URL back before the window closes and it is due at once and pushed, which is why the age
  of the *row* is part of the rule and not just the age of the event.
- One pass is bounded (`PRUNE_BATCH`), so the hour's work cannot outlast a claim's wait; the next pass takes the rest.
  The pass is best effort: a queue that cannot be pruned must not stop one being pushed.
- The pass is bounded in *work* too: 182's `seller_api_events_created_idx` holds the log by age, so "which events are
  past the window" is a walk of the aged end of it and not a read of the whole table (`seller_event_prune.rs` asserts
  the plan of `PRUNE_SQL`).
- Prune runs from the worker loop unconditionally, not only when a claim found nothing (`seller_api.rs`'s `start()`
  loop, gated on `PRUNE_EVERY`): a busy queue must not postpone it.
- The delivery queue needs no retention job of its own: a row goes with the event it delivers, by 115's
  `on delete cascade` (`115:52`). There is nothing to delete that an event was not deleted for.
- A long **write** transaction in any database of the server holds `pg_snapshot_xmin` back and can delay what the cursor
  read may promise; a long read does not. Pushing is unaffected: a push never consults the horizon.

---

## 4. Reconciliation

`events` is a log, not state; `listings` returns one full row per listing and must stop being the detection mechanism.
One new action does the comparison, in two forms, on the existing endpoint and dispatch (`connector` and
its `ACTIONS` table, `handlers/seller_api.rs`). No new route.

### 4.1 Action `reconcile`

```
{"action":"reconcile","bucketBits":8}
→ { "buckets":[ {"b":0,"n":<count>,"fp":"-4523177…"}, … one entry per bucket that holds a listing ],
    "total":<count>, "horizon":["<transaction>","<id>"] }
{"action":"reconcile","bucketBits":8,"bucket":197}
→ { "bucket":197, "members":[ {"listingId":"<uuid>","revision":"<n>"}, … ] }
```

Form one is the comparison; form two names a bucket's contents — it must exist because a consumer missing a listing
**entirely** has no id to ask for. `n` and `fp` cover the same set, so a count difference with equal `fp` is still a
mismatch. `horizon` is the position the aggregate was computed at; a mismatch whose members all sit above it is movement
rather than divergence and is re-checked next cycle. The aggregate and `horizon` come from **one statement**, so the
snapshot the digest saw is the snapshot `horizon` names; `horizon` is the highest finished position of this seller's log
below that visible horizon, and `["0","0"]` when nothing has finished.

Waiting below the horizon is only ever right about a mismatch this seller's log **can still catch up with**. A change
made while the account held no live grant is counted into `n` and `fp` and left out of the log, because there was no token
to write an event for: such a bucket sits below every horizon the action names and never moves. So a mismatch is not
deferred past the tool's own reading of it — one found at or below the horizon is repaired in this cycle, from the bucket's
members and `ids` (4.4) — and a tool that has just connected compares before it starts deferring anything.

Every `fp` and every `revision` leaves Pokoin as a **string of a whole number**: a signed 64-bit value does not survive a
JavaScript or float reader once it passes 2^53, and a fingerprint that arrives rounded is worse than none. `bucketBits`
is a whole number 1 to 16 and defaults to 8; anything else is a 400, as is a `bucket` of 2^bucketBits or more. Form one
names only the buckets that hold a listing. Form two returns its members in id order, at most 5,000 of them, with `more`
true when the bucket holds more than that.

Bucket and fingerprint, defined once, identical on both sides, from the lower-case 36-character uuid text:

```
-- both sides: Pokoin id::text over marketplace_user_listings; consumer listing_id over pokoin_seen (4.2), outcome ≠ 'deleted'
select (('x' || substr(id::text, 1, 2))::bit(8))::int as bucket,   -- bucketBits = 8 → 256 buckets
       bit_xor(('x' || left(md5(id::text || ':' || revision::text), 16))::bit(64)::bigint) as fp,
       count(*) as n
from public.marketplace_user_listings where seller_uid = $1 group by 1;
-- any bucketBits b in 1..16: the leading b bits of the first 16 bits of that text
substring(('x' || substr(id::text, 1, 4))::bit(16) from 1 for b)::int
```

The marker is `'x'` in **single** quotes: double-quoted `"x"` is an identifier, so `("x" || substr(…))` fails as
`column "x" does not exist`. `bucketBits` defaults to 8 (256 buckets — the two-hex-char form above), may be lowered, and
is part of the contract: one value per cycle on both sides. `count(*)` is a separate column because a `bit` cannot be
concatenated with text (`":" is not a valid binary digit`), so no joined digest is attempted.

Inputs: `id::text` and `revision::text` of every listing row of the seller, with **no status filter** — a `sold_out` or
`inactive` listing stays in on both sides (2.6). **A listing that no longer exists leaves both digests at once** (4.2's
outcome exclusion), with no grace window.

### 4.2 The consumer's `seen` table

The consumer digests a table of what it has been told, never its live rows: a mirror keeps no usable row for a skipped
listing, and a sold-out listing is precisely what Pokoin holds a `revision` for.

```
create table pokoin_seen (
  account_id <key type> not null, -- the consumer's own account key; its type is not fixed here
  listing_id text   not null,     -- the 36-character lower-case uuid text, verbatim
  revision   bigint not null,
  outcome    text   not null,     -- applied | sold_out | inactive | game | language | deleted | unreadable
  reason     text   not null default '',
  seen_at    timestamptz not null default now(),
  primary key (account_id, listing_id)
);
```

- One row per listing ever reported, written whether the event was applied or skipped: the only place a skip is
  remembered. `account_id` is whatever the consumer calls an account, not Pokoin's `seller_uid`.
- **Digest membership is decided by outcome, and outcome alone.** Every row with an outcome other than `deleted`
  contributes to `fp` and `n` at its stored `revision` — `sold_out`, `inactive`, `game`, `language`, `unreadable`
  included; a `deleted` row contributes nothing, on either side (2.6).
- `unreadable` means the row could not be read or interpreted, with the reason filled in; it keeps its place in the
  fingerprint at the last known `revision`, so a read failure shows as a stall rather than silence.
- A `deleted` row is kept, not pruned: the tombstone refuses a late event (2.2). It leaves the digest the moment it is set.
- Apply and the `seen` update are one transaction: a `seen` revision written without the apply is a permanent false
  match, a missing `seen` row a permanent one-row mismatch.

### 4.3 What the fingerprint proves

The fingerprint proves **which revisions the consumer holds**, not that the values behind them are right: a path neither
side renumbered can move a field. Two mechanisms, two jobs:

- `reconcile`, hourly — revision completeness, repaired bucket by bucket: (1) `reconcile` the bucket, (2) diff against
  `seen`, (3) absent locally or below Pokoin's `revision` → `listings` with those ids (4.4), applied by `revision`;
  present locally and absent upstream → a deletion (2.6).
- the weekly full read, per seller, off-peak — **values**, field by field, reporting differences: the only mechanism that
  sees a change reverted inside the retention window and the only one refreshing catalog text (1.1).

### 4.4 The listing read

```
{"action":"listings","ids":["<uuid>", …],"includeInactive":true}   -- up to 200 ids
→ { "listings": [ … ], "missing": ["<uuid>", …], "hidden": ["<uuid>", …] }
```

`missing` lists every asked id that is not a listing of this seller, in the order asked; `hidden` lists the ones that are
listings of this seller but were left out because they are inactive and `includeInactive` was not set. The two are
separate because a consumer treats an id in `missing` as **deleted**, and an inactive listing is not deleted — it can come
back, and `reconcile` counts it (4.1). A short page is never evidence of anything.

`includeInactive` is a switch of this comparison **only**: it does something when `ids` is present and nothing without it.
The paged read keeps an inactive listing back whatever the caller asks for, so a tool reaches one the other way round —
4.1's form two names it among its bucket's members with no status filter, and `ids` shows it here.

An entry of `ids` is the 36-character hyphenated uuid text, upper or lower case, and nothing else: braces, a `urn:uuid:`
prefix, the 32-character form and space padding are 400s, as is an entry that is no text and as are more than 200 entries.
The form is narrow because every answer gives the canonical **lower-case** text of an id: a generous shape that reached
the store would come back in none of `listings`, `missing` and `hidden`, and the tool would read a listing it asked for
as one that never existed. Repeats count once.

`ids` answers in full, so it replaces the paging rather than joining it: `limit` has no effect, no limit clamp is applied
to it, and the answer carries `cursor` as `null` because there is no second half to ask for. Without `ids` the answer is
today's answer plus 6.1's `revision` on each listing, paged by `cursor` and `limit` as it has always been. The `ids`
filter joins the existing `where` of the listing read (`listings`, `handlers/seller_api.rs`), and the shape, its joins,
`tool_listing` and `ctProductId` already fit a bucket repair — so no second read endpoint.

### 4.5 Cadence, and vectors

Hourly per seller, plus one cycle after 10 consecutive failed pushes, plus one on connect.
`docs/sync/reconcile-vectors.json` is committed here and mirrored in the consumer's
repository; both sides test against the file, not against each other's database.

```
{ "vectors": [ { "ids": ["<uuid>", …], "revisions": ["<n>", …], "bucketBits": 8, "deleted": ["<uuid>", …],
                 "expect": { "<uuid>": {"bucket": 0-255, "term": "<signed 64-bit as text>"} },
                 "fp": "<signed 64-bit xor as text>", "n": <count> } ] }
```

`revisions`, `term` and `fp` are strings for 4.1's reason, and `deleted` is optional: it names the ids of that case that
no longer exist, which are counted into neither `fp` nor `n` and so appear in no `expect` entry.

Four required cases: one listing; two in one bucket; an empty bucket (absent from the response, `n = 0` never appears);
and **one listing `deleted`** — the file carries the tombstoned id with its final `revision` and expects it in neither
`fp` nor `n`, which is 4.2's exclusion made testable. No vector carries a price: only the `(id, revision)` pair of a
surviving row enters the fingerprint, so a fraction-bearing `price_pkn` is proved by section 7's decimal test. A change to
the synced set (1.2) or to `bucketBits` adds vectors and a new baseline and never edits old ones; 4.1's general form is
tested at 8 and at one other value.

---

## 5. Database objects

### 5.1 Migration 171 — revision

```
create sequence if not exists public.marketplace_listing_revision_seq;
set lock_timeout = '3s';
alter table public.marketplace_user_listings
  add column revision bigint not null default nextval('public.marketplace_listing_revision_seq');
```

No backfill `update`: a volatile default numbers every row by rewriting the table once, firing no trigger and writing no
history; a retry loop wraps the statement so it never queues behind a long job (8). The same migration adds the `before
insert or update` trigger with 1.2's rules and the 17-column guard.

`scripts/sql/180_listing_revision_floor.sql` (5.3) replaces that one function and changes one line of it: where 171 draws
`nextval` for an update, it takes `greatest(nextval('public.marketplace_listing_revision_seq'), old.revision + 1)` — the
shape 5.2's delete branch already uses. Without it, a number raised above the sequence by a product-link write is taken
back down by the listing's next ordinary change, and the event of that change arrives under a key 1.3 has already spent.

### 5.2 Migrations 178 and 179 — the position, then the event trigger

Two files, applied at different times. `scripts/sql/178_seller_event_position.sql` is 3.1's column and 3.1's index and
nothing else: on the day it runs, nothing reads the column and nothing writes it, so it ships ahead of the application
that pages by it. `scripts/sql/179_seller_event_trigger.sql` is the function and the trigger, and it refuses to run
while 178's column is missing. Each reverts alone, and 178's revert refuses while 179's trigger is on the table.
The numbers the later steps below are titled by are not reserved: P3 took 180 and 181, and a migration file takes the
next free number when it is written.

An `after insert or update or delete` trigger on `marketplace_user_listings` that, when the revision moved, inserts one
`seller_api_events` row — `event_id`, `cause`, the whole body of 1.1 built with `jsonb_build_object`,
`transaction = pg_current_xact_id()`, `occurred_at = now()` (the transaction's start, 1.1) — plus the delivery fan-out for
every unrevoked grant of the seller with a webhook URL, in the statement shape of `LOG_SQL` (`seller_api.rs:45-52`). The
body reads the link table behind `ct_product_id` (1.1). The delete branch takes its own `nextval` (1.2) and sets
`deleted: true`; the insert and update branches set `false`.

**This trigger is the only writer of a listing's `seller_api_events` row once it is on the table**; 5.3 emits nothing, so
one body builder, one key (1.3) and one shape serve every change. The application's own log path stays for one release
beside it and cannot collide with it: it keeps its old key `listing:<outbox row>` — not the trigger's — and its insert
writes nothing while an enabled `marketplace_user_listings_event_trg` exists, the test being inside the statement so there
is no window between checking and writing. 179 makes the switch exact: after `lock table public.marketplace_user_listings
in share row exclusive mode` it refuses while an unprocessed `listing.changed` row waits in `public.marketplace_outbox`,
because that change is one the old path was going to log and the trigger never saw; the operator runs the file again a
moment later. The old path is removed in a later release (9 step 2).

The existing audit trigger (`marketplace_user_listings_audit_trg`, bound at `scripts/sql/listing-pipeline.sql:247-251`,
live body `scripts/sql/128_channel_synced_audit.sql:13`) is **not** extended: it classifies sale reasons for sold-price
statistics, and as a later `after … for each row` trigger reading a stamped `revision`, order does not matter.

### 5.3 Migrations 180 and 181 — product-link changes

Two files. `scripts/sql/180_listing_revision_floor.sql` is 5.1's floor. `scripts/sql/181_cardtrader_link_trigger.sql` is
the trigger on `public.marketplace_cardtrader_product_links`
(`scripts/sql/089_cardtrader_seller_inventory_sync.sql:17-31`). Its entire job is to raise the number of the listings a
link write moved; it writes no event of its own.

**The rule**, narrower than "the link row changed". 1.1 reads `ct_product_id` from the `ct:` prefix of
`source_listing_id` when that names a product, and only otherwise from the link row — so a link write changes what a
reader of the events sees only when it changes the product *that listing's event would carry*. The listing is raised
exactly then:

- the product its link row carried before the statement and the one it carries after are different, read with the digits
  rule below; and
- the listing's own `ct:` prefix names no usable product. For a listing whose prefix names one, 1.1's field is that
  product whatever the link row holds, so a raise would write an event that changed nothing — and a group hand-over,
  which picks its recipient by `source_listing_id = 'ct:' || ct_product_id`, would write one on every member receiving a
  product it already named.

Both halves are read again on the locked listing rows, in the `where` of the one `update`, and not only in the filter that
collects them. The filter reads the listing table as this transaction sees it; a session that commits a usable prefix
while this trigger waits on the row has changed what that listing's event names in the meantime, and a listing whose event
names the same product as before must be raised by nothing.

So a link arriving for a listing of no prefix writes the event that carries the product; a link going writes the one that
clears it; a link moving from one prefixless listing to another writes one event for each. An update that touches only
`last_seen_at`, `last_ct_quantity` or `missing_from_ct`, and an `on conflict do update` that changes neither product,
write nothing. An import that writes a listing and then its link is one event, not two.

```
update public.marketplace_user_listings l
   set revision = greatest(nextval('public.marketplace_listing_revision_seq'),
                           coalesce(l.revision, 0) + 1)
 where l.id = any (<the affected listing ids, ascending>)
   and <that listing's ct: prefix names no usable product>;
```

- **Statement-level, with transition tables**: three `after` triggers (insert, update, delete) sharing one function, each
  declaring only the tables its own event can provide. A row trigger would raise one listing per link row — 500 for an
  import — and take the listing locks in whatever order the statement happened to run its rows. A statement that named no
  listing whose product moved returns without touching the listings table, and a link row of no `listing_id`, an empty or
  whitespace product, or a listing already deleted is not an error and raises nothing. A link row of another seller is
  raised like any other listing: 1.1's read of the link table names no seller, so that product is the listing's as much
  as anyone's, and 5.2's grant check — not this trigger — is what decides who is written anything.
- **The digits rule** is `public.ct_product_digits(text)`, one immutable SQL function: trim the same six whitespace
  characters 179 trims, then 1 to 20 digits, then not all zeros. 179 keeps its own copy of the text, because it is on
  main and live and this file changes nothing in it, so
  `crates/commerce/tests/listing_link_trigger_flow.rs` proves the two agree over plain and padded values, leading zeros,
  all zeros, 21 digits, letters, empty and null.
- **It writes no event.** 5.2's `after update` trigger sees the number move and writes the one event, so a link change
  takes the same body builder, key and fan-out as any other change. 1.2's `before` trigger keeps the number this
  statement named instead of drawing a second one, and would have failed the statement had it gone down; 180's floor is
  what keeps the listing's *next* change above a number raised here.
- **Lock order: the affected listing rows first, in ascending `id`, then the one `update`** — the trigger locks all of
  them `for no key update` before writing any, so two statements touching the same listings take them in one order. A
  transaction that holds a listing with no usable prefix and *then* moves that listing's link row could meet a cycle
  with this trigger; **no path does that**. The writers that hold listing rows at all are the three group-leave
  statements of `listing_sync.rs:624-630` and the fold job (`apps/api/src/jobs/group_products.rs:562-569`), and the
  listings they hold carry a committed prefix naming the product the link row names — the hand-over picks its recipient
  by `source_listing_id = 'ct:' || ct_product_id`, and the fold relabels its members to the kept product — so the rule
  above drops every one of them before any lock is taken. `listing_link_trigger_flow.rs` proves both halves: two
  sessions over the same two listings — one unlinks both in one statement and stays open, one arrives on both in the
  other order — both finish with 089's key standing, and a leave racing that product's relink finishes with the leave
  holding the listing the link row left. A third case commits a prefix under a trigger that is already waiting on the
  listing, and the link write that then finishes raises nothing. No retry and no ordering rule beyond this trigger is
  needed.
- **What a reader sees, with one narrow exception**: a leave whose event was built while another session's relink of
  the same product had not yet committed names the product its link row has already left, and no later event corrects
  it until that listing changes again — which the next push of that listing does. It is asserted in the same test and
  nothing is built for it.
- Guarded, one transaction, safe to run twice, refused on a replica. It checks 089 (the table and its
  one-link-per-listing key, which is what lets an inserted row be the first thing to name its listing), 171, 178, 179 and
  180. It is reverted before 180's revert, which refuses to run while these triggers are on the table.

### 5.4 Migration 182 — delivery state

Shipped as `scripts/sql/182_seller_batch_delivery.sql`. `seller_api_grants.batch_delivery boolean not null default false`
(2.3), and beside it the grant's turn: `webhook_claimed_at`, `webhook_retry_at` and `webhook_failures smallint not null
default 0` — the counter the wait of 2.5 is raised from, so a grant is stood down 30 s, then four times as long, capped at
5 min, and the counter itself is capped (`least(webhook_failures + 1, 1000)`) so the power cannot leave `double precision`
and fail the statement that records a dead endpoint's thousand-and-first answer. On `seller_webhook_deliveries`,
`delivered_via text not null default 'push'` — `push` for a `2xx`, `read` for a row closed by a cursor read at or below
its event (2.4, 3.3) — with `delivered_at` set by both and 3.4's retention treating them alike, and `rank smallint not
null default 0`, 1's urgency written by the fan-out: 0 for a stock, status or deletion change, 1 for a price or a plain
update.

The claim's index is the pending one, and it carries both halves of the order 2.5 picks rows by:

```
create index … on public.seller_webhook_deliveries (grant_id, rank, available_at, id)
  where delivered_at is null and attempts < 8;
```

`PICK_SQL`, `CLAIM_SQL` and 182's header repeat that predicate word for word — `delivered_at is null`, `attempts < 8` —
so a queue of dead rows and backed-off ones is answered by a probe of the index rather than by a walk over it. The
earliest not-accepted position per grant (2.4) is not an index: `SETTLED_SQL` reads the grant's open rows, which a grant
holds only while it has work, and bounds its backward walk of 178's position index by the grant's own oldest delivery.

The third index 182 builds is not the queue's but the log's, and it belongs to 3.4:

```
create index … on public.seller_api_events (created_at);
```

Without it the hourly prune answers "which events are past the window" by reading every event the seller ever had.

### 5.5 The prune's constants

3.4's event prune, as `EVENT_RETENTION_DAYS`, `PRUNE_BATCH` and `PRUNE_EVERY` beside the existing constants of
`seller_api.rs`. The delivery queue needs no job of its own: a row goes with its event, by 115's cascade (3.4).

---

## 6. Outbound contract (consumer → Pokoin)

### 6.1 Every write reply carries `revision`

`list`, `stock`, `update` and `unlist` return `revision` beside the fields they already return and the consumer stores it
with the push result, so it always holds a base (8). It is the number the row holds when **this call's transaction
commits**, and it is present even when the write changed nothing. Where the transaction wrote the row once, the statement
carries that number out of its `returning`; a write that takes a copy off its CardTrader product writes the row twice more
before it commits — the group leave clears the `ct:` prefix, and 181's trigger raises the number of a listing whose product
link was handed over — so there the row is read once more **inside** the transaction, just before the commit, on the lock
the transaction has held since it read the row, and that one row is the number, the outbox event and the answer. Never a
read after the commit: another writer may hold the row by then, and a reply naming its number would describe a state this
call never wrote.
It is a string of a whole number, for 4.1's reason; `listings` (4.4) and `events` (3.3) carry it the same way.
The sequence is one for every listing of every seller (1.2), so a write raises the row to a **higher** number, never to
the next one, and a seller's numbers are not consecutive: neither a gap nor the distance between two numbers says
anything.

**Two traps in what a reply's number means.**

- `list` answers `created:false` for a replayed `idempotencyKey`, and it can answer with a listing it **matched** to the
  item rather than one it inserted. Either names a row whose contents this call never described, so the number is a base
  for a copy the tool has not read: the consumer reads that listing with `listings` and `ids` (4.4) before it keeps the
  number against a copy.
- A write that did **not** name `ifRevision` answers the number the row holds after that write, and nothing more: another
  writer may have changed other fields of the row just before it, unchecked by this call. So a number alone is no proof
  the tool's copy is whole. The consumer keeps it as its copy's version only when the write named `ifRevision` — then the
  row was tested against that number under the row lock, and the row the answer describes is that row as this write
  committed it (6.2), the one the number was read from — or when the answer is the whole
  `listing` that `update` carries. Otherwise it waits for the event or reads the listing.

### 6.2 `ifRevision` on `stock` and `update`

```
{"action":"stock","listingId":"…","targetQuantity":4,"ifRevision":"<revision>"}
```

- Absent, the action behaves exactly as it does today. Present, it accepts a number or a string of one, and a value below
  1 or of any other shape is a 400. A `null` is the field not being there, so it is treated as absent, never as 0.
- The test runs twice: on the row the action read ahead of the transaction, and on the row read `for update` inside the
  write (`handlers/listings.rs`, `update_listing_written`) before anything of it is done. A mismatch at either rolls the
  transaction back, which is what keeps the event and the queue row out of it. The statement that sets the row carries no
  third test of the number: the row is held `for update` from that second read to the commit, so nothing can move it
  between the test and the write, and a predicate that cannot be false says nothing about which writes were refused.
- On mismatch **nothing changes** — no event, no outbox row, no call to another service — and the answer is `409` with
  code `revision_conflict`, `meta.listing` carrying the **current row** in the read shape, `revision` included. The
  refusal is answered from the row itself — the read ahead of the transaction for the first test, the row read under the
  lock for the second, and a fresh read from the write database when a refusal reaches the answer of the action — so the
  number it names is the one the row holds when the tool is answered, never
  the one the tool named. It carries none of the enrichments a `listings` read adds (sold minimums, pricing
  group, external key): refusing a write answers from the row, and asks no other service to do it.
- **A row that is gone is `404`, never a conflict.** The `for update` read inside the write's
  transaction finds no row when a delete stands between the connector's read of the listing and this
  write: the transaction rolls back and answers `Listing not found for this seller.` **whether or not
  `ifRevision` was named.** A `409` there would hand the tool a `meta.listing` that is no listing at
  all and tell it to rebase on it, and there is nothing left to rebase on.
- `update` can reach CardTrader and the price store before it writes: the test runs **before** any of that, and again
  under the row lock the write holds.
- The consumer rebases onto that row and retries: quantity as a **difference** from the value it thought it was changing,
  every other field as the person set it. Three attempts, then the copy is shown as "needs a look"; it is never silently
  overwritten in either direction.

All of it is additive on existing actions — `listings`, `events`, `sales` keep their shapes plus 3.3's and 4.4's fields,
`reconcile` is 4.1, the quantity limit stays `0..=99`, refused not clamped (2.8) — so no consumer is forced to change.

---

## 7. Conflicts and their tests

Each conflict has one deterministic outcome in 1–6, cited below, and one test that proves it. Names are under
`crates/commerce/tests/` unless prefixed. Assertions that appear only here:
the oversold test covers the refused decrement recording the order and setting the mark, both quantity writes skipping a
marked row, and a seller cancel clearing it; the reprice test that 2,000 repriced listings yield ≤2,000 events, none for
unchanged prices, one batch of 100, and a sale inside 2.5's target with the storm still queued.

| Conflict | Test |
|---|---|
| Both sides sold the last copy (2.1); quantity authority on a platform-owned copy | `seller_api_flow.rs`: two grants, interleaved events; consumer-side, plus `cardtrader_zero_flow.rs` |
| Oversold double sale (2.9) | new `crates/external/tests/cardtrader_oversell_flow.rs` |
| Delete against update (1.2, 1.3) | new `listing_event_flow.rs`: either order leaves quantity 0; a hard delete leaves `fp` and `n` in the cycle it lands (2.6, 4.2) |
| Group join or leave (2.7, 5.3) | `listing_link_trigger_flow.rs`: the three statements of `listing_sync.rs` in one transaction, in handler order → two events, both the leaver's (the prefix going while the link still names it, then the link itself moving), and no number at all for the member that receives it, because that statement picks a member whose own `ct:` prefix names the product |
| Two writers, one row, same instant (1.2); two writes in one transaction (3.2) | P1's first test; `listing_event_flow.rs`: a statement lowering `revision` fails with the trigger's error and the row keeps its number |
| A `ct:` prefix committed under a link write already waiting on that listing (5.3) | `listing_link_trigger_flow.rs`: the label holds the listing, the link write waits at `for no key update`, the label commits → the link write finishes and raises no number and writes no event, because its `update` reads the prefix on the locked row |
| Other games and variants (1.2); a seller connecting late (3.3) | `seller_api_flow.rs`: multi-game fixtures, grant lifecycle |
| A push lost, repeated or out of order (2.2, 2.4) | new `seller_event_delivery.rs`: drop a batch → stall, read, converge; [51-100] then [1-50] → same state, one cursor |
| Every attempt failed, then one read (2.4, 3.3, 5.4) | `seller_event_delivery.rs`: exhaust one delivery → one `events` read marks it `delivered_via = 'read'` → the **next** batch's `settledThrough` is past it, and the stored cursor never moved backwards |
| A sale that also queues a channel job (9 step 8) | new `sale_reaches_channels.rs`: one CardTrader decrement, one pending `set_qty`; a retry of the same order adds neither |
| Consumer down past retention (3.4) | new `seller_event_prune.rs` |
| A push hours late; clock skew; a replay; secret rotation (1.2, 1.4) | `seller_api_flow.rs` retry cases; unit-assert `event_id` holds no date; replay after 400 s refused; two grants, one event to both, revoke one → deliveries stop |
| Old and new versions side by side (6.2) | no-`revision` event over a row that has one → full read; unknown action cached briefly |
| Zero picks and their undo | pick in one transaction with its events, undo a compensating write → `zero_picks_flow.rs`, `zero_only_floor_flow.rs` |
| A reprice of thousands (1.2, 2.3, 2.5); a decimal price (1.1) | new `reprice_storm_events.rs`; three decimals → exact string in the event, echoed through `update` |
| An unsent local edit meets an event (2.8); reader/receiver race (2.10) | consumer-side rebase and concurrent read/push, plus 6.2's 409 test |

---

## 8. Measurements and alert limits

Per seller, labelled `{seller_uid, grant_id}`.

| Metric | Source | Limit → action |
|---|---|---|
| `sync_lag_seconds` | event `created_at` → `delivered_at` (`115:39,55`), p50/p95/p99 per grant | p95 > 30 s → page |
| `apply_lag_seconds` | highest applied `revision` and when, in `reconcile` as `appliedThrough` — the SLA number | p95 > 5 s → page (2.5); > 30 s → outage |
| `settled_stall_seconds`, `batch_size` | time since `settledThrough` last moved per grant while batches arrive; events per push p50/p99 | stall > 600 with `batch_size` > 0 → page: a gap the 10-minute read did not close (2.4); a stall clearing at the read is that path working |
| `push_queue_depth`, `push_oldest_seconds`, `push_dead`, `accepted_by_read` | undelivered rows per grant; deliveries out of attempts; rows a cursor read closed, by `delivered_via` (5.4) | ticket at rising p99; `push_dead` > 0 → ticket naming the seller, force their `reconcile`; `accepted_by_read` rising with `push_dead` quiet means pushes are failing |
| `events_per_hour`, `price_storm_events_per_hour` | per seller; the storm detector | > 10× the seller's trailing p95 → info, suppress `push_dead` paging while it holds |
| `reconcile_ms`, `reconcile_response_bytes`, `seller_requests_per_day` | per seller per cycle; reads per rolling 24 h | ticket if the aggregate exceeds its budget, or reads exceed the agreed daily budget |
| `mismatch_buckets`, `mismatch_repair_seconds` | from `reconcile` | > 0 for 3 cycles → ticket; one cycle is repair |
| `unreadable_rows`, `skipped_per_seller` | counts by `outcome` from `seen`, in the `reconcile` request | > 0 → ticket: an unreadable row is a hole in the fingerprint |
| `value_diffs_per_full_read` | the weekly read (4.3) | > 0 → ticket: matching fingerprint, differing values |
| `horizon_pin_seconds` | `now() − min(xact_start)` over `pg_stat_activity` **where `backend_xid is not null`**, every database, plus events the horizon held back (3.4) | > 30 s → ticket, with `apply_lag_seconds`: a pinned writer, not a slow receiver. Never swap the horizon filter for a wall-clock heuristic — that reintroduces stranding; fix the long writer |
| `revision_retries` | `lock_timeout` retries (5.1); `40P01` on a product-link write (5.3), which should stay zero | `lock_timeout` retries growing → a bulk job fighting the lock order; a non-zero `40P01` → a new writer that holds a listing with no usable prefix before writing its link row |
| `ifrevision_conflicts` | 409s per grant, how many resolved within three retries | rising unresolved → rebase logic wrong, not a conflict rate |

---

## 9. Rollout

Per seller behind a flag; nothing writes a live seller's stock before it has been compared in shadow; every step ships and
reverts alone. **Additive Pokoin steps go live as soon as their tests pass, batched where they can be** — a step nothing
reads cannot affect a seller. **Exactly two waits: steps 6 and 7**, each **at least one full day on a seller account
created for this purpose, then three days on the first real seller**; the two windows may overlap once the test account is
clean.

1. **5.1** — nothing reads `revision`. Gate: 1.2's two-session test green, `lock_timeout` retries logged, bulk write
   latency unchanged. Undo: drop trigger and column.
2. **5.2, in two migrations at two times** — 178 goes live alone (nothing reads the column yet), then the application on
   both hosts, then 179. `log_listing_event` keeps its own key and **stops itself** inside its insert while an enabled
   trigger exists (5.2), so no release has to switch it over. Gate: 179 refuses while a `listing.changed` row waits
   unprocessed in `marketplace_outbox` — the drain is what the operator clears and runs the file again; after it, one read
   of a seller's log holds exactly one event per change. Undo: 179's revert, then 178's. The old path is removed in a later
   release.
3. **5.3–5.5**. Gate: a link arriving for a listing of no prefix produces the one event naming that product and a link
   going the one clearing it, while a hand-over moves no number on the member that keeps the product; two sessions over
   the same two listings — one unlinking both, one arriving on both in the other order — both finish with 089's key
   standing, and so does a leave racing that product's relink, with no session waiting on a listing; a prefix committed
   under a trigger already waiting on that listing raises nothing. Run 181 while the link writes are quiet (5.3). Undo:
   181's revert, then 180's.
4. **Reads** — 3.3, 4.1, 4.4, the vectors file, 6.1, 6.2; no consumer is bound to them before step 6. Undo: revert; an
   unknown action is a cached no-op.
5. **Push** — 2.3–2.5 and the `X-Pokoin-*` headers, per grant. `batch_delivery` is set for a token only when **both**
   hosts run the application that reads it (182's header): a host that does not batch would answer a batching token
   with one event per push, and the flag is a promise about the shape of the body. Gate: `settled_stall_seconds` quiet,
   one sale inside the target while a batch of 100 flows. Undo: clear the flag.
6. **WAIT — the consumer writes to a copy.** Events go to a **scratch copy, never live stock**; the snapshot reader stays
   authoritative and compares. **Day one, the test account:** every kind of change is triggered there — external-platform
   sale, bulk import and its undo, catalog re-stamp, hard delete, link, group leave, conflicting quantity push — each
   producing one event and one matching apply; a kind that did not happen is triggered **before that day ends**, never
   deferred to the next window, since a silent category is not a passing test. **Then three days on the first real
   seller.** Both windows pass on one assertion, for every listing: the event-applied copy equals the reader-applied copy
   on quantity, status, price to the exact decimal, location and facets, including rows recorded as skipped, `unreadable`
   or outcome `deleted` — zero divergences.
7. **WAIT — live beside the comparing reader.** Behind the account flag events write live stock; the reader keeps running,
   compare-only (2.10), reporting instead of correcting. Same shape as step 6 — one day on the test account, three on the
   first real seller — and it may begin while step 6's real-seller days run, once the test account is clean. Both close on
   **zero** `mismatch_buckets`, **zero** `value_diffs_per_full_read`, `apply_lag_seconds` p95 under 5 s,
   `settled_stall_seconds` quiet. Undo: flip the flag; the reader's next cycle is the repair.
8. **Sale reaches every channel** — the take and its rollbacks enqueue the outbox event so a connected channel gets its
   `set_qty` job (P7). Gate: `sale_reaches_channels.rs` — a test sale produces the job and exactly one CardTrader
   decrement; a retry of the same order neither.
9. **Oversold** — migration 176, the mark, the reconcile skips, the both-orders read (P8, P9).
10. **The reader becomes a repair tool** — hourly `reconcile`, bucket repair, the weekly value read of 4.3, on the same
    test account before any real one.
11. **Remove the snapshot poller** — delete the full-read loop and its snapshot apply path; keep the targeted writes,
    tombstones, `seen`, `reconcile` and the weekly read: a removal, not a switch-off. Gate: step 7's closed days, test
    account and first real seller, at zero mismatch buckets, zero value differences, 2.5's latency target met. Undo:
    restore the previous commit; step 10's weekly read makes a restore cheap.

---

## 10. Work items (Pokoin)

One item is one worker. **No file appears in two items that run together**; hence `seller_api.rs`,
`handlers/seller_api.rs` and `listing_sync.rs` each have one owner.

| Item | Does | Files it owns | Needs |
|---|---|---|---|
| P1 | 1.2 in full; **first test: two sessions on one listing — the second waits, then takes the higher number and sees the first's value** | new `scripts/sql/171_listing_revision.sql`, new `crates/commerce/tests/listing_revision_order.rs` | — |
| P2 | 1.1 in full: the delete branch's own number and `deleted: true`, the link-table read behind `ct_product_id`, the fan-out; 3.1's column and index; 3.2 and the cursor half of 3.3 for `events` and `sales`; the old log path writes nothing while the trigger is on the table | new `scripts/sql/178_seller_event_position.sql` and `scripts/sql/179_seller_event_trigger.sql` with their reverts, `crates/commerce/src/seller_api.rs` and the `events`/`sales` read in `handlers/seller_api.rs` (P4 and P5 go on in those two), `schema/marketplace.sql`, `docs/SELLER_API.md`, new `crates/commerce/tests/listing_event_flow.rs` | P1 |
| P3 | 5.3 in full: 1.1's prefix decides what a link write may raise, one `update` per statement, no event from this trigger, and 180's floor under the raised number | new `scripts/sql/180_listing_revision_floor.sql` and `scripts/sql/181_cardtrader_link_trigger.sql` with their reverts, `schema/marketplace.sql`, new `crates/commerce/tests/listing_link_trigger_flow.rs`, 1.1's counterpart, 2.7, 5.1–5.3 and 7's two link rows of this spec | P2 |
| P4 | 2.3–2.5 push side; `batch_delivery`; `delivered_via` with 2.4's read-acceptance rule; `X-Pokoin-*`; `log_listing_event` and its key removed once 179's trigger is the only writer (5.2 stops it inside the statement, 9 step 2); terminal-only prune from the busy branch; delivery metrics | `crates/commerce/src/seller_api.rs` (`:45-52`, `:392-435`, `:530-640`), `crates/commerce/src/listing_sync.rs` (`:1007-1010`, `:1067-1102`), new `scripts/sql/182_seller_batch_delivery.sql` with its revert — the number moved from 174 while this was being written — and the two test files P12 names for it, `crates/commerce/tests/seller_event_delivery.rs` and `seller_event_prune.rs` | P2 |
| P5 | 3.3 incl. the read's acceptance of deliveries at or below its cursor; `reconcile` in both forms; `listings` with `ids[]`/`includeInactive`/`missing[]` | `crates/commerce/src/handlers/seller_api.rs` (`:45-50`, `:133-181`, `:569-660`, `:1890-1964`, `:2010-2014`) | P2, P4 |
| P6 | 6.1, 6.2; `insert_import_listing` taking a transaction | `crates/commerce/src/handlers/listings.rs` (`:1707-1710`, `:2699-2808`) | P1, P5 |
| P7 | a sale enqueues the outbox event (9 step 8) **without becoming a second CardTrader stock write**: the order path stays the only one, and the channel job stores no number, coalesces, and is read at execution | `crates/commerce/src/handlers/orders.rs` (`:127`, `:271-297`, `:318`, `:1448-1462`), new `crates/commerce/tests/sale_reaches_channels.rs` | P4 |
| P8 | 2.9: the mark on a refused mirror decrement, the channel order recorded, `REACTIVATE_HIDDEN_SQL` and `APPLY_CT_QUANTITY_SQL` skipping an open mark, nothing cancelled automatically | new `scripts/sql/176_listing_oversold.sql`, `crates/external/src/cardtrader/webhook.rs`, `crates/external/src/cardtrader/sync.rs`, new `crates/external/tests/cardtrader_oversell_flow.rs` | P2 |
| P9 | the seller's both-orders surface for an open mark | new `crates/commerce/src/handlers/oversold.rs`, `crates/commerce/src/lib.rs` (one route line) | P8 |
| P10 | section 8's metrics, alert rules, prune jobs | `apps/api/src/jobs/outbox_prune.rs`, `apps/api/src/jobs/mod.rs`, `ops/monitoring/prometheus/alerts.yml`, `apps/api/src/jobs/reprice.rs` | P4, P5 |
| P11 | contract text for 1.4, 2.3, 2.4, 3.2, 3.3, 4.1–4.4, 6.1, 6.2 | `docs/SELLER_API.md`, `docs/CARDTRADER_SELLER_SYNC.md` | P4, P5, P6 |
| P12 | 7's cross-cutting tests except P1's, P2's and P8's; the vectors file | `crates/commerce/tests/`'s `seller_event_cursor.rs`, `seller_event_delivery.rs`, `seller_event_prune.rs`, `reprice_storm_events.rs`, `seller_api_flow.rs`, `seller_reconcile_flow.rs` (4.1, 4.4, 4.5) and `seller_if_revision_flow.rs` (6.1, 6.2); `specs/tla/listing-outbox/Model.tla`, `docs/sync/reconcile-vectors.json` | P4, P5, P6 |

Waves, file-disjoint by construction: **1** P1 · **2** P2, P3, P8's SQL, P12's TLA and vectors · **3** P4 first, then P5
(3.3's acceptance writes 5.4's column), with P6, P8's webhook and sync halves and P9 · **4** P7, P10, P11 · **5** P12's
remaining tests. P4 and P5 are the long poles: no shadow comparison starts before both are in. Every test file section 7
names has exactly one owner here.

`channel_orders` and `channel_sync_jobs` stay their own box's (`docs/TCGPLAYER_SYNC_BOX.md`): this design adds rows to the
first under a channel that box never queries (2.9) and none to the second, since the box claims by channel
(`channel_sync.rs:72`) and `require_channel` accepts only its own (`:499-505`).
