-- scripts/sql/182_seller_batch_delivery.sql
-- db: writer
-- phase: expand
--
-- The delivery queue learns to send in batches (spec 2.3, 2.5, 3.3, 5.4). Five columns, all of
-- them state the push worker needs and none of them read by an application that does not batch:
--
--   * `seller_api_grants.batch_delivery` — the grant opted into batching. Off is the default, so
--     a grant created before this file keeps being sent one event per push.
--   * `seller_api_grants.webhook_claimed_at` — when this grant was last picked, so the grant that
--     waited longest goes first and one shop's wall of price changes never holds the worker.
--   * `seller_api_grants.webhook_retry_at` and `.webhook_failures` — after a failed push, no
--     delivery of that grant is claimed before the next try, and the wait grows with the number
--     of pushes that failed. Counted on the grant and capped at five minutes, because a row that
--     cannot be delivered must not hold every other event of the shop behind a 32-hour wait; the
--     rows themselves keep their own attempt counts and backoff (2.3).
--   * `seller_webhook_deliveries.rank` and `.delivered_via` — `rank` is how urgently a row is
--     wanted, 0 first and 1 after it, so a stock or status change sorts ahead of a wall of
--     repricings. `delivered_via` says how a row was closed: `push` by a `2xx`, `read` by a cursor
--     read at or below its event (2.4, 3.3).
--
-- `rank` is a column and not a parse of the event body: the trigger is the only writer of a
-- listing delivery, it knows the mutation word as it builds the event, and a claim that read a
-- jsonb body to work the rank out would do it on every retry of every row. 0 for everything except
-- a listing event whose `mutation` is `LISTING_PRICE_CHANGED` or `LISTING_UPDATED`, the two words
-- a reprice storm writes; 1 puts them behind a sale, a delete and a status change. The order path
-- (`LOG_SQL`) and the application's own listing path (`LISTING_LOG_SQL`) in
-- `crates/commerce/src/seller_api.rs` name no rank and take the default of 0, which is right for
-- both: an order event is urgent, and the listing path logs only while 179's trigger is not
-- installed.
--
-- 179's function is replaced with its own text plus this one value, so its fan-out names `rank`
-- in its insert list. Nothing else about it changes, and the copy is deliberate: rewriting the
-- body builder here would make two sources of truth for what a listing event says. 179's trigger
-- needs no change, because it runs the function.
--
-- Needs 115 (the grants, the log, the queue), 178 (the position `settledThrough` is computed from)
-- and 179 (whose function text this extends). The file checks all three and refuses otherwise. Its
-- revert puts 179's text back and drops these columns.
--
-- Order of the switch: this file runs **before** the application that batches, and the application
-- that is running keeps working. Every column has a default the old build neither names nor reads;
-- the old claim still orders the queue over the whole table on 115's
-- `seller_webhook_deliveries_pending_idx`, which is untouched.
--
-- What the switch does to a token that never asked for batches: its body is unchanged — one event, the
-- same envelope — but not its order or its pace. `rank` is written for every grant by the function
-- this file replaces, so a stock, status or deletion change of a plain grant goes before its price
-- changes, and the wait after a failed push is kept on the grant (`webhook_retry_at`,
-- `webhook_failures`) for a plain grant too, so an endpoint that will not answer stands its own token
-- down and no other one's. That is 2.5, which is a rule about the queue and not about the batch body.
--
-- `batch_delivery` is set for a token only when **both** hosts run the application that reads it: a
-- host that does not batch would answer a batching token with one event per push, and the flag is a
-- promise about the shape of the body.
--
-- Cost: `add column … not null default` is a catalog update, so no row is rewritten and the only
-- lock is the brief ACCESS EXCLUSIVE, which `lock_timeout` turns into a refusal to repeat rather
-- than a queue behind a long transaction. The three index builds are inside this transaction, so
-- they are not `concurrent` and they block writes to the table each one indexes while it runs; on a
-- busy queue run one `create index` by itself with `create index concurrently` first — every
-- statement here is guarded, so the run afterwards builds nothing again. The `delivered_via` check is
-- added `not valid` and validated in the same transaction, which holds the weaker lock while it scans.
--
-- Safe to run twice: every statement is guarded, and a second run adds no column, builds no index
-- and writes no row.
--
-- Reverting waits for the switch back: run `scripts/sql-reverts/182_seller_batch_delivery.revert.sql`
-- only after the application from **before** this one runs again, on both hosts. This build names the
-- columns that revert drops — `batch_delivery` in the grant read every token request makes, `rank` in
-- the claim, `delivered_via` in the answer of a push — so a revert that lands while it is still
-- running turns a token read and a push into an error.
--
-- The spec's section 10 named this file `174_seller_batch_delivery.sql` when that row was written.
-- The number moved before the file was cut, and 174 and 175 are used by nothing: this ships as 182,
-- which is the number section 5.4 and row P4 carry too.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/182_seller_batch_delivery.sql
--
-- Undo: scripts/sql-reverts/182_seller_batch_delivery.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$ begin
  if to_regclass('public.seller_api_grants') is null
     or to_regclass('public.seller_api_events') is null
     or to_regclass('public.seller_webhook_deliveries') is null then
    raise exception 'apply scripts/sql/115_seller_api_grants.sql first: the grants, the event log and the delivery queue are not here';
  end if;
  if not exists (select 1
                   from pg_attribute a
                   join pg_class c on c.oid = a.attrelid
                   join pg_namespace n on n.oid = c.relnamespace
                  where n.nspname = 'public'
                    and c.relname = 'seller_api_events'
                    and a.attname = 'transaction'
                    and not a.attisdropped) then
    raise exception 'apply scripts/sql/178_seller_event_position.sql first: an event has no position';
  end if;
  -- The function below is 179's text with one value added. Creating it over a schema
  -- with no trigger to run it and no product links for its body to read would leave
  -- the operator with a function nothing calls and a listing write that can fail.
  if not exists (select 1
                   from pg_proc p
                   join pg_namespace n on n.oid = p.pronamespace
                  where n.nspname = 'public'
                    and p.proname = 'marketplace_listing_event_log') then
    raise exception 'apply scripts/sql/179_seller_event_trigger.sql first: the listing event trigger is not here';
  end if;
end $$;

-- Everything between the next two lines is the columns this file adds, and nothing else. They are
-- marked because a schema that cannot take this file whole still needs them: 182's guard refuses to
-- run without 179's function, and a test schema with no product links has no such function to have.
-- `crates/commerce/tests/support/seller_schema.rs` reads this part out of the file, so the columns a
-- test adds are the columns this file adds and there is one text of them.
-- columns begin
-- The grant's batching choice, its turn, its retry time and its own failure count. Each of
-- them is written only by name and read only by the batched claim and by the answer. The
-- failures live on the grant and not on the rows because a grant pushes a batch: one endpoint
-- that will not answer has to hold its own grant off the loop and nothing else's.
alter table public.seller_api_grants
  add column if not exists batch_delivery boolean not null default false,
  add column if not exists webhook_claimed_at timestamptz,
  add column if not exists webhook_retry_at timestamptz,
  add column if not exists webhook_failures smallint not null default 0;

-- Urgency, 0 first, and how a row was closed. Both defaults are the behaviour of
-- today, so a row already in the queue is answered correctly by them without a
-- single update.
alter table public.seller_webhook_deliveries
  add column if not exists rank smallint not null default 0,
  add column if not exists delivered_via text not null default 'push';
-- columns end

do $$ begin
  if not exists (select 1
                   from pg_constraint
                  where conname = 'seller_webhook_deliveries_delivered_via_check'
                    and conrelid = 'public.seller_webhook_deliveries'::regclass) then
    alter table public.seller_webhook_deliveries
      add constraint seller_webhook_deliveries_delivered_via_check
      check (delivered_via in ('push', 'read')) not valid;
  end if;
end $$;

-- Guarded, so a second run does not re-scan the queue for a check it holds already.
do $$ begin
  if exists (select 1
               from pg_constraint
              where conname = 'seller_webhook_deliveries_delivered_via_check'
                and conrelid = 'public.seller_webhook_deliveries'::regclass
                and not convalidated) then
    alter table public.seller_webhook_deliveries
      validate constraint seller_webhook_deliveries_delivered_via_check;
  end if;
end $$;

-- The index the batched claim walks: the rows of one grant that still want an attempt,
-- in the order they are wanted. It leads with `grant_id` because a claim is always for
-- exactly one grant (2.5: grants take turns, one batch each), then `rank` for
-- urgency, then `available_at` and `id` so the oldest row of the rank that is due goes
-- first. The predicate is the pick's and the claim's own words, `delivered_at is null
-- and attempts < 8`, so the planner can take this index for either statement: a closed
-- row and a row that is out of attempts are both left out of the standing of the queue,
-- and what a claim reads is the pending part of a queue of a million rows. A dead row
-- stays visible to the read-acceptance of 3.3 and to `settledThrough`, which is why the
-- index below is partial on `delivered_at is null` alone.
create index if not exists seller_webhook_deliveries_pending_grant_idx
  on public.seller_webhook_deliveries (grant_id, rank, available_at, id)
  where delivered_at is null and attempts < 8;

-- The earliest not-accepted position of a grant (2.4): `settledThrough` is the
-- greatest position with no delivery of the grant at or below it still awaiting
-- acceptance, so the query that finds the blocker wants exactly the open rows of one
-- grant, keyed by the event they wait on. It is also what the read-acceptance of 3.3
-- and the prune of 3.4 look a grant's open rows up by.
create index if not exists seller_webhook_deliveries_grant_open_idx
  on public.seller_webhook_deliveries (grant_id, event_pk)
  where delivered_at is null;

-- The log by age, for 3.4's retention. The hourly prune asks one question of the log — which events
-- are older than the window — and it asks it of a table whose whole purpose is to grow: without this
-- index that question is a scan of every event the seller ever had, every hour, on the way to the few
-- of them a month has retired. The rest of `PRUNE_SQL`'s work is per candidate row, so the rows it
-- looks at are the ones it may take and no others.
create index if not exists seller_api_events_created_idx
  on public.seller_api_events (created_at);

-- 179's function, with the rank its fan-out stores: the same text, plus `ev_rank` and
-- one name in the insert list.

create or replace function public.marketplace_listing_event_log()
returns trigger
language plpgsql
as $$
declare
  -- The row the event describes and the values that key it. Every name here is
  -- deliberately unlike a column of any table the statement below touches:
  -- plpgsql replaces a bare word that is both a variable and a column with the
  -- variable, silently.
  ev_row record;
  ev_seller text;
  ev_rev bigint;
  ev_cause text;
  ev_mutation text;
  -- How urgently the delivery of this event is wanted: 0 first, 1 behind it (2.5).
  ev_rank smallint;
  ev_key text;
  ev_prefix text;
  -- The whitespace `ct_product_digits` trims, which for ASCII text is space, tab,
  -- newline, carriage return, form feed and vertical tab. The vertical tab is
  -- written as `\x0B`: an escape string reads `\v` as the letter v, so writing it
  -- that way would trim a v off a value. Both halves of ct_product_id strip
  -- exactly this, so an event never names a product different from the one
  -- `listings` names.
  ev_space text := E' \t\n\r\f\x0B';
  ev_price numeric;
  -- PKN_PER_EUR_CENT (crates/commerce/src/domain/money.rs), display only.
  ev_pkn_per_cent numeric := 2;
begin
  -- The event follows a number that moved, whoever moved it. An insert always
  -- has one; an update only when it changed the row's number, so a statement
  -- that touched nothing a consumer mirrors writes nothing.
  if tg_op = 'INSERT' then
    ev_row := new;
    ev_rev := new.revision;
    ev_cause := 'listing.create';
    ev_mutation := 'LISTING_CREATED';
  elsif tg_op = 'UPDATE' then
    if new.revision is not distinct from old.revision then
      -- Nothing a consumer mirrors moved, so nothing is written — and the row is
      -- left here, before anything reads ev_row. PL/pgSQL evaluates every field
      -- reference of an expression: `x and ev_row.col …` fails on a record it
      -- never assigned even when x is false. A trigger on this table must never
      -- break a write that works today.
      return new;
    end if;
    ev_row := new;
    ev_rev := new.revision;
    if new.status = 'inactive' then
      -- The seller's delete: off the market, and still on the books.
      ev_cause := 'listing.destroy';
      ev_mutation := 'LISTING_DELETED';
    else
      -- Three causes and no per-field one (1.1). `mutation` is the outbox vocabulary
      -- of listing_sync.rs:mutation() read off the row pair, for the logs only and
      -- close to that function, not equal to it — the header of
      -- scripts/sql/179_seller_event_trigger.sql names where the two differ. A write
      -- path that changes the row without an outbox row still gets a word for it.
      ev_cause := 'listing.update';
      ev_mutation := case
          when new.status = 'sold_out' or coalesce(new.quantity_available, 0) <= 0
            then 'LISTING_SOLD'
          when new.status = 'paused' then 'LISTING_DEACTIVATED'
          when new.status = 'active' and coalesce(old.status, '') not in ('', 'active')
            then 'LISTING_REACTIVATED'
          when new.price_pkn is distinct from old.price_pkn then 'LISTING_PRICE_CHANGED'
          when new.quantity_available is distinct from old.quantity_available
            then 'LISTING_QUANTITY_CHANGED'
          else 'LISTING_UPDATED' end;
    end if;
  else
    ev_row := old;
    -- A delete draws a number of its own, so it cannot be swallowed by the key of
    -- the update before it. And it takes the greater of that draw and the row's own
    -- number plus one: a number raised by hand above what the sequence has reached
    -- must not leave the delete below what a reader already holds. No number at all
    -- counts as 0 here.
    ev_rev := greatest(nextval('public.marketplace_listing_revision_seq'),
                       coalesce(old.revision, 0) + 1);
    ev_cause := 'listing.destroy';
    ev_mutation := 'LISTING_DELETED';
  end if;

  -- Every branch assigned ev_row by now: an update that moved no number left at
  -- its own return. A row of no seller or of no number cannot be keyed, and an
  -- event nobody can order is worse than none.
  if coalesce(ev_row.seller_uid, '') = '' or ev_rev is null or ev_row.id is null then
    if tg_op = 'DELETE' then
      return old;
    end if;
    return new;
  end if;

  ev_seller := ev_row.seller_uid;
  -- A `numeric` that is not finite cannot enter jsonb at all: `Infinity` and
  -- `NaN` raise there and the listing write would fail with them. A price that
  -- got past its own check is therefore read as zero here, and only here. The
  -- test is arithmetic because jsonb refuses a value that is not equal to any
  -- number: multiplying by zero leaves a finite price at zero, and turns
  -- `Infinity`, `-Infinity` and `NaN` into `NaN`, which equals no number. Both
  -- sides carry an explicit type so the statement resolves the same way every
  -- version does.
  ev_price := case
      when ev_row.price_pkn::numeric * 0::numeric = 0::numeric
        then ev_row.price_pkn::numeric
      else 0::numeric end;
  ev_key := 'listing:' || ev_row.id::text || ':' || ev_rev::text;
  -- The `ct:` half of ct_product_id; the link table is the other half, below.
  ev_prefix := btrim(case when ev_row.source_listing_id like 'ct:%'
                          then substr(ev_row.source_listing_id, 4)
                          else '' end, ev_space);
  -- 182's one addition. A reprice storm writes `LISTING_PRICE_CHANGED` or
  -- `LISTING_UPDATED` and nothing else, so those two words are the bulk that may
  -- wait; a sale, a delete and a status change stay at 0 and are claimed first.
  -- Every branch above assigned ev_mutation, and the early returns left before it.
  ev_rank := case when ev_mutation in ('LISTING_PRICE_CHANGED', 'LISTING_UPDATED')
                  then 1 else 0 end;

  -- One statement per event, in the shape of LOG_SQL
  -- (crates/commerce/src/seller_api.rs): a seller with no unrevoked grant
  -- costs the exists() probe and nothing else — no event row, so the
  -- returning list is empty and the fan-out writes no delivery either. The
  -- key of the spec's 1.3 makes a change written twice one event.
  with ev as (
    insert into public.seller_api_events (seller_uid, event_id, cause, body)
    select ev_seller, ev_key, ev_cause,
           jsonb_build_object(
             'id', ev_key,
             'time', extract(epoch from now())::bigint,
             'cause', ev_cause,
             'object_class', 'Listing',
             'object_id', ev_row.id::text,
             'mode', 'live',
             'data', jsonb_build_object(
               'listing_id', ev_row.id::text,
               'revision', ev_rev,
               'transaction', pg_current_xact_id()::text,
               'occurred_at', to_char(now() at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
               'card_id', coalesce(ev_row.card_id, ''),
               'game', case when coalesce(ev_row.marketplace_game, '') = ''
                            then 'pokemon' else ev_row.marketplace_game end,
               'name', coalesce(ev_row.card_name, ''),
               'set_name', coalesce(ev_row.set_name, ''),
               'collector_number', coalesce(ev_row.collector_number, ''),
               'quantity', coalesce(ev_row.quantity_available, 0),
               'status', coalesce(ev_row.status, ''),
               'price_pkn', ev_price,
               'price_eur_cents', round(ev_price / ev_pkn_per_cent),
               'condition', coalesce(ev_row.condition, ''),
               'language', coalesce(ev_row.language, ''),
               'reverse', coalesce(ev_row.reverse, false),
               'first_edition', coalesce(ev_row.first_edition, false),
               'signed', coalesce(ev_row.signed, false),
               'altered', coalesce(ev_row.altered, false),
               'foil_state', coalesce(ev_row.foil_state, ''),
               'variant_state', coalesce(ev_row.variant_state, ''),
               'sealed', coalesce(ev_row.sealed, false),
               'graded', coalesce(ev_row.graded, false),
               'location', coalesce(ev_row.location, ''),
               -- Only digits name a product, and never all of them: the same
               -- test the read of a listing applies (ct_product_digits).
               'ct_product_id', case
                   when ev_prefix ~ '^[0-9]{1,20}$'
                        and trim(leading '0' from ev_prefix) <> '' then ev_prefix
                   else (select btrim(l.ct_product_id, ev_space)
                           from public.marketplace_cardtrader_product_links l
                          where l.listing_id = ev_row.id
                            and btrim(l.ct_product_id, ev_space) ~ '^[0-9]{1,20}$'
                            and trim(leading '0' from btrim(l.ct_product_id, ev_space)) <> ''
                          limit 1)
                 end,
               'source_listing_id', coalesce(ev_row.source_listing_id, ''),
               'deleted', (tg_op = 'DELETE'),
               'mutation', ev_mutation,
               'cause_detail', ''
             ))::text
    where exists (select 1 from public.seller_api_grants g
                   where g.seller_uid = ev_seller and g.revoked_at is null)
    on conflict (seller_uid, event_id) do nothing
    returning id
  )
  insert into public.seller_webhook_deliveries (grant_id, event_pk, rank)
  select g.id, ev.id, ev_rank
    from ev, public.seller_api_grants g
   where g.seller_uid = ev_seller
     and g.revoked_at is null
     and g.webhook_url <> ''
  on conflict (grant_id, event_pk) do nothing;

  if tg_op = 'DELETE' then
    return old;
  end if;
  return new;
end;
$$;

-- The trigger of 179 needs no change: it runs the function this file replaced.

commit;
