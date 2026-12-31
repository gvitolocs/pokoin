-- scripts/sql-reverts/180_listing_revision_floor.revert.sql
-- reverts: scripts/sql/180_listing_revision_floor.sql
-- db: writer
-- destructive: puts 171's function text back, which lets an ordinary change of a
-- watched column take a number below the one the row already carries; nothing may
-- raise a number above the sequence while this runs, so 181's revert comes first.
--
-- What the release afterwards does: a listing whose number stands above what
-- `marketplace_listing_revision_seq` has reached goes backwards at its next watched
-- change, and that change is one a consumer that follows one listing's numbers
-- forward never reads — or, when the draw lands exactly on a number the listing
-- already used, an event whose key 1.3 gives it is already in the log and
-- `on conflict (seller_uid, event_id) do nothing` drops it. Nothing else changes:
-- the numbers already stored stay, and an update that names its own higher number
-- is accepted exactly as it was before 180.
--
-- The order of an undo. Run this after
-- scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql, never before it: that
-- trigger is what raises a listing above the sequence as a matter of routine, and it
-- relies on this floor to keep the listing's next change above it. The file refuses
-- to run while that trigger is on the link table. Run this before
-- scripts/sql-reverts/171_listing_revision.revert.sql: that one drops the function
-- this one writes, and 171's revert after this file would leave nothing behind. This file
-- makes the same three checks 180 makes, so a database 171 was never applied to is refused
-- rather than left holding a trigger function nothing calls.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- A disabled trigger counts as a missing one, as in 179: with it disabled nothing
-- raises a number above the sequence, so reverting around it is safe.
do $$ begin
  if exists (select 1
               from pg_trigger t
               join pg_class c on c.oid = t.tgrelid
               join pg_namespace n on n.oid = c.relnamespace
              where n.nspname = 'public'
                and c.relname = 'marketplace_cardtrader_product_links'
                and t.tgname like 'marketplace_cardtrader_product_links_bump_%'
                and t.tgenabled <> 'D') then
    raise exception 'apply scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql first: a product-link write still raises a change number above the sequence';
  end if;
end $$;

-- The same three checks 180 makes, for the same reason: this file writes a trigger function,
-- and on a database 171 was never applied to it would write one nothing calls.
do $$ begin
  if to_regprocedure('public.marketplace_listing_revision_bump()') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: nothing moves a listing change number';
  end if;
  if to_regclass('public.marketplace_listing_revision_seq') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: the change numbers have no sequence to draw from';
  end if;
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
end $$;

create or replace function public.marketplace_listing_revision_bump()
returns trigger
language plpgsql
as $$
begin
  if tg_op = 'INSERT' then
    new.revision := nextval('public.marketplace_listing_revision_seq');
    return new;
  end if;

  -- The statement moved the number itself: that is the value it wanted, as
  -- long as it does not unwind what the row already carries.
  if new.revision is distinct from old.revision then
    if new.revision < old.revision then
      raise exception using
        errcode = '22023',
        message = 'listing_revision_lowered',
        detail = format('revision %s is below the stored %s', new.revision, old.revision);
    end if;
    return new;
  end if;

  if new.quantity_available is distinct from old.quantity_available
     or new.status is distinct from old.status
     or new.price_pkn is distinct from old.price_pkn
     or new.location is distinct from old.location
     or new.card_id is distinct from old.card_id
     or new.marketplace_game is distinct from old.marketplace_game
     or new.condition is distinct from old.condition
     or new.language is distinct from old.language
     or new.reverse is distinct from old.reverse
     or new.first_edition is distinct from old.first_edition
     or new.signed is distinct from old.signed
     or new.altered is distinct from old.altered
     or new.foil_state is distinct from old.foil_state
     or new.variant_state is distinct from old.variant_state
     or new.sealed is distinct from old.sealed
     or new.graded is distinct from old.graded
     or new.source_listing_id is distinct from old.source_listing_id then
    new.revision := nextval('public.marketplace_listing_revision_seq');
  end if;
  return new;
end;
$$;

commit;
