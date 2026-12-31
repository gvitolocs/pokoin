-- scripts/sql/180_listing_revision_floor.sql
-- db: writer
-- phase: expand
--
-- A listing's change number never goes backwards, and that now holds for a number
-- that was taken above the sequence. `public.marketplace_listing_revision_bump` is
-- 171's function and this file replaces it with the same text and one line changed:
-- where 171 drew `nextval` for an update, the row takes
-- `greatest(nextval(…), old.revision + 1)` — which is what 179's delete branch
-- already does for a delete, and for the same reason.
--
-- Why the function and not the writers. A statement may take the number itself: 1.2
-- keeps `new.revision` when the statement named a higher one, so a row can carry a
-- number above what the sequence has reached — by hand, by an operator repairing a
-- listing, and from scripts/sql/181_cardtrader_link_trigger.sql onward because a
-- product-link write raises a listing to `greatest(nextval(…), revision + 1)` and
-- then stands above the sequence until the sequence catches up. 171's update branch
-- drew `nextval` alone, so the next change of a watched column set a number *below*
-- the one the row carried. Nothing refuses that: the comparison of 1.2 guards the
-- number a statement named, not the one the trigger draws, so the row went
-- backwards. A consumer that follows one listing's numbers forward (the spec's 5.1)
-- has no reason to read a change below what it holds, so that change was never
-- mirrored; and a draw that landed exactly on a number the listing had already used
-- keyed the new event on 1.3's `listing:<id>:<revision>` of the old one, whose
-- `on conflict (seller_uid, event_id) do nothing` then swallowed it. With the floor
-- the next change is the row's own number plus one, which is above everything a
-- reader of that listing can already hold.
--
-- `greatest` ignores a null argument, so a row carrying no number still takes the
-- draw and `old.revision + 1` never fails on one. The insert branch is untouched: a
-- new row has no number to stand above, and an update that named its own higher
-- number keeps it exactly as 171 does.
--
-- Expand-only: one function body. No table, no index, no stored number changes, and
-- 171's trigger and 179's stay bound to the function a `create or replace function`
-- leaves in place, so this file needs no trigger statement. Safe to run twice: a run
-- over an applied schema writes the same text again and moves nothing.
--
-- It is guarded, so it refuses a database 171 was never applied to rather than
-- creating half of the rule here.
--
-- Apply it after scripts/sql/171_listing_revision.sql, and before
-- scripts/sql/181_cardtrader_link_trigger.sql, which refuses to run without it.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/180_listing_revision_floor.sql
--
-- Undo: scripts/sql-reverts/180_listing_revision_floor.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- All three are 171's. Without the function there is nothing to replace, and without the
-- sequence the replaced body could not draw a number at all. The trigger is what calls the
-- function, so a database where it is missing or disabled would be left holding a body
-- nothing runs — a half-rule, which is what these checks are here to refuse.
do $$ begin
  if to_regprocedure('public.marketplace_listing_revision_bump()') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: nothing moves a listing change number';
  end if;
  if to_regclass('public.marketplace_listing_revision_seq') is null then
    raise exception 'apply scripts/sql/171_listing_revision.sql first: the change numbers have no sequence to draw from';
  end if;
  -- A disabled trigger is refused with a missing one, as in 179 and 181.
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
    new.revision := greatest(nextval('public.marketplace_listing_revision_seq'), old.revision + 1);
  end if;
  return new;
end;
$$;

commit;
