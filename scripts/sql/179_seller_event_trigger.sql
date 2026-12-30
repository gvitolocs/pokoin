-- scripts/sql/179_seller_event_trigger.sql
-- db: writer
-- phase: expand
--
-- One event per listing change, written where the change is written. An
-- `after insert or update or delete` trigger on `marketplace_user_listings`
-- adds one `seller_api_events` row whenever the listing's change number moved,
-- and queues it for every unrevoked grant of that seller that has a webhook URL.
-- A listing never changes its seller: no code path does that.
-- The rule lives in the database, so a write path no application code logs from
-- — a bulk reprice, an import, a stock mirror, a hard delete — is still an event.
--
-- The event body is the after-image of the row, built in SQL so the price keeps
-- its decimal: nothing here goes through a float, and a price that is not a
-- finite number is written as zero rather than failing the listing write. Its
-- `mutation` is for the logs only: close to `listing_sync::mutation()` and not
-- equal to it. An `inactive` row whose quantity is 0 is LISTING_DELETED here and
-- LISTING_SOLD there, because that function looks at the quantity before the
-- status; a price change on a listing that holds no quantity is LISTING_SOLD here
-- and LISTING_PRICE_CHANGED there, because that function only counts a quantity
-- the request body carried, and this trigger reads the row alone.
-- A delete takes a change number of its own and reports `deleted: true`; a
-- listing switched to `inactive` is a destroy that keeps its row.
--
-- `ct_product_id` follows the `ct:` prefix of `source_listing_id` and otherwise
-- reads the product-link row, so an event never names a product different from
-- the one `listings` names. What it cannot see is a link written after the
-- change: a listing created before its product link is an event whose
-- `ct_product_id` is null, and nothing may read that field as final before
-- scripts/sql/173_cardtrader_link_trigger.sql, which raises the listing's number
-- when a link arrives and so writes the event that carries it.
--
-- Needs 171 (it reads the change number, a delete draws its own number from 171's
-- sequence, and only 171's before trigger ever moves one), 178 (the position every
-- event is written at, which the cursor of the reader orders by), 115 (the event
-- log, the grants and their unique keys) and 089 (the product links the body reads);
-- the file checks those and refuses to run if one is missing. Because of 171's
-- sequence this file is reverted before
-- scripts/sql-reverts/171_listing_revision.revert.sql, and 178's revert refuses to
-- run while this trigger is here.
--
-- Apply it after the application that reads the log by the pair of 178 is running
-- on both hosts. The order is what makes the switch safe:
--
--   1. this file's guards, then `lock table ... in share row exclusive mode` on
--      the listing table, which stops new listing changes for the rest of the
--      transaction;
--   2. a refusal while an unprocessed `listing.changed` row is waiting in
--      `public.marketplace_outbox`. Such a row is a change the application's own
--      log path had still to write an event for, and from this trigger exists that
--      path writes nothing (its insert carries the `pg_trigger` test of
--      `crates/commerce/src/seller_api.rs`), so the change would fall between the
--      two. The refusal names how many rows wait and the first ten as
--      `id (attempts n)`; a row of 8 attempts is not claimed again, so the operator
--      sets its `attempts` to 0, the worker writes its event, and the file runs
--      again. The file itself skips nothing. The lock, `lock_timeout` and the
--      refusal make a run against a busy queue fail rather than half-apply;
--   3. the function and the trigger, in one transaction with the two above.
--
-- The undo runs in the same order backwards: this file's revert while the application
-- that reads the log by the pair of 178 is still up, and only then may that
-- application go back to a build from before. An old build beside this trigger writes
-- a second event for one change — its own log path and the trigger, under two keys —
-- and pages the log by id.
--
-- Safe to run twice: every statement is guarded, and a second run over an applied
-- schema writes no event, drops no row and changes no index.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/179_seller_event_trigger.sql
--
-- Undo: scripts/sql-reverts/179_seller_event_trigger.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$ begin
  if to_regclass('public.marketplace_user_listings') is null then
    raise exception 'public.marketplace_user_listings is not here';
  end if;
  if to_regclass('public.seller_api_events') is null then
    raise exception 'apply scripts/sql/115_seller_api_grants.sql first: the seller event log is not here';
  end if;
  if to_regclass('public.marketplace_cardtrader_product_links') is null then
    raise exception 'apply scripts/sql/089_cardtrader_seller_inventory_sync.sql first: the product links are not here';
  end if;
  if to_regclass('public.marketplace_outbox') is null then
    raise exception 'apply scripts/sql/096_marketplace_outbox.sql first: the listing outbox is not here';
  end if;
  if not exists (select 1
                   from pg_attribute a
                   join pg_class c on c.oid = a.attrelid
                   join pg_namespace n on n.oid = c.relnamespace
                  where n.nspname = 'public'
                    and c.relname = 'marketplace_user_listings'
                    and a.attname = 'revision'
                    and not a.attisdropped) then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: listings carry no change number';
  end if;
  -- A delete draws a number of its own from 171's sequence, so without it every
  -- delete of a listing would fail inside this trigger.
  if to_regclass('public.marketplace_listing_revision_seq') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: the change numbers have no sequence to draw from';
  end if;
  -- 171's before trigger is the only thing that moves a listing's number. Without
  -- it — never created, or disabled with `alter table … disable trigger`, which
  -- leaves the row in pg_trigger — no update ever changes the number this trigger
  -- compares, so the log would go silent for every listing change while each write
  -- kept working. A disabled trigger and a missing one are refused alike.
  if not exists (select 1
                   from pg_trigger t
                   join pg_class c on c.oid = t.tgrelid
                   join pg_namespace n on n.oid = c.relnamespace
                  where n.nspname = 'public'
                    and c.relname = 'marketplace_user_listings'
                    and t.tgname = 'marketplace_user_listings_revision_trg'
                    and t.tgenabled <> 'D') then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: nothing moves a listing change number';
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
  -- Both `on conflict` clauses of the trigger stand on a key of 115. Under a
  -- schema without one, every listing write would fail with "no unique or
  -- exclusion constraint matching the ON CONFLICT specification", so the file
  -- refuses instead of installing that.
  if to_regclass('public.seller_api_events_event_key') is null
     or to_regclass('public.seller_webhook_deliveries_event_key') is null then
    raise exception 'apply scripts/sql/115_seller_api_grants.sql first: the event log has no key to write against';
  end if;
end $$;

-- Nothing may change a listing between the check below and the trigger, because a
-- change committed in between is one the old path was going to log and the new one
-- did not see. SHARE ROW EXCLUSIVE conflicts with the ROW EXCLUSIVE a write of the
-- table takes, so this waits out what is running and refuses what will not finish.
lock table public.marketplace_user_listings in share row exclusive mode;

do $$
declare
  waiting bigint;
  named text;
begin
  select count(*) into waiting from public.marketplace_outbox
   where event_type = 'listing.changed' and processed_at is null;
  if waiting = 0 then
    return;
  end if;
  -- Named, because a refusal the operator has to act on must say which rows.
  select string_agg(one_row, ', ' order by id) into named
    from (select o.id,
                 o.id::text || ' (attempts ' || o.attempts::text || ')' as one_row
            from public.marketplace_outbox o
           where o.event_type = 'listing.changed' and o.processed_at is null
           order by o.id limit 10) first_rows;
  raise exception 'the listing outbox holds % unprocessed listing.changed rows, the first of them named here: % — the old log path has not written their events yet, run this file again once the worker has drained them. A row of 8 attempts is not claimed again, so set its attempts to 0 and the worker writes its event. This file skips no row of the queue.',
    waiting, named;
end $$;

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

-- Replace rather than drop and create: `drop trigger` takes the strongest lock on the table
-- and would queue every reader of it behind this migration, and a re-run has nothing to drop
-- in the first place.
--
-- PostgreSQL runs the row triggers of one kind on one table in trigger-name
-- order, and this name sorts after marketplace_user_listings_audit_trg, the
-- after trigger of 128. Both read the revision 171's before trigger stamped, so
-- the order asks nothing of either: the audit trigger classifies the change for
-- sold-price statistics, this one logs it for the seller's tools.
create or replace trigger marketplace_user_listings_event_trg
  after insert or update or delete on public.marketplace_user_listings
  for each row execute function public.marketplace_listing_event_log();

commit;
