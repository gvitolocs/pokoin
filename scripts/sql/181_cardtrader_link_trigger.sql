-- scripts/sql/181_cardtrader_link_trigger.sql
-- db: writer
-- phase: expand
--
-- A product link that changes what a listing stands on is a change of that listing. Three
-- statement-level `after` triggers (insert, update, delete) on `marketplace_cardtrader_product_links`
-- raise the change number of every listing the statement moved onto or off a CardTrader product, and
-- 179's trigger sees the number move and writes the event and its deliveries. This file writes no
-- event of its own.
--
-- The rule, narrower than "the link row changed": an event names a product from the `ct:` prefix of
-- `source_listing_id` when that names one, and only otherwise from the link row, so a listing is
-- raised only when the product its link row carried before the statement and the one it carries after
-- differ *and* its own prefix names no usable product. `public.ct_product_digits` is that digits rule
-- in one immutable function — trim the same six whitespace characters 179 trims, then 1 to 20 digits,
-- then not all zeros — and 179 keeps its own copy of the text, because it is on main and live, so
-- `pokoin-rust/crates/commerce/tests/listing_link_trigger_flow.rs` proves the two agree. An import
-- that writes a listing and then its link stays one event, not two. The prefix test is read twice,
-- once while the listings are collected and once on the locked rows of the final `update`: a session
-- that commits a prefix in between has already changed what that listing's event names.
--
-- The order of locks: every listing the statement touched is locked ascending `id`, all of them,
-- before any is written, and one `update` raises them. A transaction that holds a listing with no
-- usable prefix and *then* moves that listing's link row could meet a cycle with this trigger; no
-- path does that. The writers that hold listing rows at all — the three group-leave statements of
-- `crates/commerce/src/listing_sync.rs` and the fold job of `apps/api/src/jobs/group_products.rs` —
-- hold listings whose committed prefix names the product the link row names, which the rule above
-- drops before any lock. Nothing here needs a retry, and no writer needs an order of its own.
--
-- What a reader sees, with one narrow exception: a leave whose event was built while another
-- session's relink of the same product had not yet committed names the product its link row has
-- already left, and no later event corrects it until that listing changes again — which the next push
-- of that listing does.
--
-- What it costs, and when to run it: a link write now waits for a transaction that holds one
-- of the listings it raises, so a statement that moves links onto a listing someone is editing
-- stands behind that edit. One statement that moves N products writes N listing rows, N audit
-- rows, N statistics updates and N events. Run this while the link writes are quiet, because
-- it takes the strongest lock on the link table for a moment.
--
-- Needs 089, 171, 178, 179 and 180, and refuses to run if one is missing; the checks say which. Both
-- functions are invoker functions, so the rule of 124 leaves PUBLIC EXECUTE on them and this file
-- grants nothing. Safe to run twice. Revert it before
-- scripts/sql-reverts/180_listing_revision_floor.revert.sql, which refuses to run while these triggers
-- are on the table, and only then before 179's revert.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/181_cardtrader_link_trigger.sql
--
-- Undo: scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$ begin
  if to_regclass('public.marketplace_cardtrader_product_links') is null then
    raise exception 'apply scripts/sql/089_cardtrader_seller_inventory_sync.sql first: the product links are not here';
  end if;
  -- The insert and delete branches read one side only and say that the listing
  -- carried no product on the other side of this statement. That is true because one
  -- link row at a time can name a listing; without that key, a second row naming the
  -- same listing would be taken for a change and would write an event that changed
  -- nothing.
  if to_regclass('public.marketplace_cardtrader_product_links_listing_uidx') is null then
    raise exception 'apply scripts/sql/089_cardtrader_seller_inventory_sync.sql first: nothing keeps one product link per listing';
  end if;
  if to_regclass('public.marketplace_user_listings') is null then
    raise exception 'public.marketplace_user_listings is not here';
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
  -- A raise draws a number here, so without the sequence every link write that moves
  -- a product would fail inside this trigger.
  if to_regclass('public.marketplace_listing_revision_seq') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: the change numbers have no sequence to draw from';
  end if;
  -- A number raised here enters the row through 171's before trigger, and that is also
  -- what refuses a write that would put a listing back below a number a reader already
  -- holds. A disabled trigger is refused with a missing one, as in 179.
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
  if not exists (select 1
                   from pg_trigger t
                   join pg_class c on c.oid = t.tgrelid
                   join pg_namespace n on n.oid = c.relnamespace
                  where n.nspname = 'public'
                    and c.relname = 'marketplace_user_listings'
                    and t.tgname = 'marketplace_user_listings_event_trg'
                    and t.tgenabled <> 'D') then
    raise exception 'apply scripts/sql/179_seller_event_trigger.sql first: a raised change number would write no event';
  end if;
  -- 180's floor, read off the body of 171's function: nothing else records that it is
  -- there. Without it the next ordinary change of a listing drawn below the number
  -- raised here undoes that raise, and an event whose key 1.3 already gave an older
  -- change is dropped by `on conflict do nothing`.
  if not exists (select 1
                   from pg_proc p
                   join pg_namespace n on n.oid = p.pronamespace
                  where n.nspname = 'public'
                    and p.proname = 'marketplace_listing_revision_bump'
                    and p.prosrc like '%greatest(nextval(''public.marketplace_listing_revision_seq'')%') then
    raise exception 'apply scripts/sql/180_listing_revision_floor.sql first: the next ordinary change would fall below a number raised here';
  end if;
end $$;

-- The digits rule, in the one place this file keeps it. The whitespace is the same six
-- characters 179's body trims and for the same reason: the vertical tab is written
-- `\x0B` because an escape string reads `\v` as the letter v, so writing it that way
-- would trim a v off a value. `immutable` because it reads nothing but its argument, so
-- the statements below can fold it and an index may one day stand on it. A null in, a
-- null out; no input raises.
create or replace function public.ct_product_digits(raw text)
returns text
language sql
immutable
as $$
  select case
           when btrim(raw, E' \t\n\r\f\x0B') ~ '^[0-9]{1,20}$'
                and trim(leading '0' from btrim(raw, E' \t\n\r\f\x0B')) <> ''
             then btrim(raw, E' \t\n\r\f\x0B')
         end;
$$;

create or replace function public.marketplace_listing_link_bump()
returns trigger
language plpgsql
as $$
declare
  -- The listings this statement moved onto or off a product. Every name here, and every
  -- alias below, is unlike a column of either table: plpgsql replaces a bare word that is
  -- both a variable and a column with the variable, silently.
  raised uuid[];
begin
  -- Which listings carry a different product than before this statement. Each event reads
  -- only the transition tables its own trigger declared (see the header).
  if tg_op = 'INSERT' then
    -- The new row's product is the whole change: 089's key lets one link row name a
    -- listing, so nothing named it before.
    select array_agg(distinct link_new.listing_id)
      into raised
      from new_rows link_new
     where link_new.listing_id is not null
       and public.ct_product_digits(link_new.ct_product_id) is not null;
  elsif tg_op = 'DELETE' then
    select array_agg(distinct link_old.listing_id)
      into raised
      from old_rows link_old
     where link_old.listing_id is not null
       and public.ct_product_digits(link_old.ct_product_id) is not null;
  else
    -- One row per listing either side named, with the product it stood on before and the
    -- one it stands on after. An aggregate, not a `limit 1` read: two rows naming one
    -- listing is odd data, not an error, and must not be read either way by chance.
    select array_agg(moved.id order by moved.id)
      into raised
      from (
        select named.listing_id as id,
               max(named.product) filter (where named.side = 'before') as was_product,
               max(named.product) filter (where named.side = 'after') as now_product
          from (
                select link_old.listing_id,
                       public.ct_product_digits(link_old.ct_product_id) as product,
                       'before' as side
                  from old_rows link_old
                union all
                select link_new.listing_id,
                       public.ct_product_digits(link_new.ct_product_id),
                       'after'
                  from new_rows link_new
               ) named
         where named.listing_id is not null
         group by named.listing_id
      ) moved
     where moved.was_product is distinct from moved.now_product;
  end if;

  if raised is null then return null; end if;

  -- Of those, only the listings whose own `ct:` prefix names no product: for a listing
  -- whose prefix names one, 179's body reads the prefix and never looks at the link row,
  -- so its event names the same product whatever this statement did. A listing no longer
  -- in the table drops out here, no event and no error, and this sort is the lock order.
  -- This read is a filter, nothing more — the value a concurrent session is committing is
  -- not visible here — so the same test is applied to the locked rows below.
  select array_agg(l.id order by l.id)
    into raised
    from public.marketplace_user_listings l
   where l.id = any (raised)
     and public.ct_product_digits(case when l.source_listing_id like 'ct:%'
                                       then substr(l.source_listing_id, 4)
                                       else '' end) is null;

  if raised is null then return null; end if;

  -- All of them, in ascending id, before any is written: one order for two statements.
  perform 1
    from public.marketplace_user_listings l
   where l.id = any (raised)
   order by l.id for no key update;

  -- One statement for a statement's worth of link rows. 180's floor is what the number is
  -- measured against, and no number at all counts as 0. The prefix is read a second time
  -- here, on rows this statement holds: a session that committed one while this trigger
  -- waited above has changed what that listing's event names, and a listing whose event
  -- names the same product as before is raised by nothing.
  update public.marketplace_user_listings l
     set revision = greatest(nextval('public.marketplace_listing_revision_seq'),
                             coalesce(l.revision, 0) + 1)
   where l.id = any (raised)
     and public.ct_product_digits(case when l.source_listing_id like 'ct:%'
                                       then substr(l.source_listing_id, 4)
                                       else '' end) is null;

  return null;
end;
$$;

-- Replace rather than drop and create, as in 179: a re-run has nothing to drop in the
-- first place, and drop-then-create takes the strongest lock on the table twice over, with
-- a window in between in which a link write raises nothing. Three triggers because each
-- event may declare only the transition tables it can provide, and they share one function
-- so the rule is in one place.

create or replace trigger marketplace_cardtrader_product_links_bump_ins
  after insert on public.marketplace_cardtrader_product_links
  referencing new table as new_rows
  for each statement execute function public.marketplace_listing_link_bump();

create or replace trigger marketplace_cardtrader_product_links_bump_upd
  after update on public.marketplace_cardtrader_product_links
  referencing old table as old_rows new table as new_rows
  for each statement execute function public.marketplace_listing_link_bump();

create or replace trigger marketplace_cardtrader_product_links_bump_del
  after delete on public.marketplace_cardtrader_product_links
  referencing old table as old_rows
  for each statement execute function public.marketplace_listing_link_bump();

commit;
