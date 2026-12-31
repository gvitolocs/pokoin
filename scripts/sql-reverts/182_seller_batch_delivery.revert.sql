-- scripts/sql-reverts/182_seller_batch_delivery.revert.sql
-- reverts: scripts/sql/182_seller_batch_delivery.sql
-- db: writer
-- destructive: drops the batching state of the grants and the urgency and the
-- `delivered_via` answer of the delivery queue, and puts 179's function back. The
-- events, their bodies, their positions, their deliveries and 179's trigger stay.
--
-- What has to be true before this runs:
--
--   * the application from **before** 182 is running again, on **both** hosts. Not merely that no
--     batching build is up: this build names the columns below on paths that have nothing to do with
--     batching — the grant read of every token request names `batch_delivery`, the claim names `rank`
--     and the answer of a push names `delivered_via` — so a revert that lands while it is still
--     serving turns every token read and every push into an error, and 179's fan-out makes a listing
--     write fail with them. One host running the new build is enough for that: the columns are gone
--     for both of them.
--   * nothing else has to be drained. An open delivery of rank 1 becomes a row of no rank, which the
--     old claim orders by `id` alone, so no event is dropped and none is sent twice.
--   * a consumer that was told `batch: true` is told nothing by this file. Its
--     deliveries stay open and the old build sends them one at a time, which is the
--     shape a non-batching grant always had; `delivered_via = 'read'` is gone with the
--     column, so a row a cursor read closed is indistinguishable from one a `2xx`
--     closed afterwards. That is why a read-acceptance of this build's `events` action
--     is not remembered: run this file only when a grant that opted into batching is
--     willing to be a plain grant again.
--
-- 179's function text goes back verbatim, from
-- scripts/sql/179_seller_event_trigger.sql: it is the only writer of a listing
-- delivery, and leaving 182's version installed over a queue with no `rank` column
-- would make every listing change fail in its after trigger. The trigger of 179 needs
-- no change, since it runs the function.
--
-- 178's position and 115's tables are untouched, and so is everything 171 added: the
-- log keeps its order and listings keep their change numbers.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- Two of the three indexes of 182 read the columns below, so they go first. Dropping an index
-- the queue does not use is cheap; `if exists` keeps a run over a schema that never applied
-- 182 from failing. The log's age index goes with them because 182 built it: the prune of the
-- build this revert returns to has run without it all along, and an hourly retention that reads
-- a little more of the log is the price of the switch back.
drop index if exists public.seller_webhook_deliveries_pending_grant_idx;
drop index if exists public.seller_webhook_deliveries_grant_open_idx;
drop index if exists public.seller_api_events_created_idx;

-- 179's function, word for word, so the fan-out names no rank again.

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
  insert into public.seller_webhook_deliveries (grant_id, event_pk)
  select g.id, ev.id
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


-- The check goes with the column it constrains, and both halves of the delivery state
-- go with the columns 182 added.
alter table public.seller_webhook_deliveries
  drop column if exists delivered_via,
  drop column if exists rank;

alter table public.seller_api_grants
  drop column if exists batch_delivery,
  drop column if exists webhook_claimed_at,
  drop column if exists webhook_retry_at,
  drop column if exists webhook_failures;

commit;
