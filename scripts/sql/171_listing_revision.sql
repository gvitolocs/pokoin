-- scripts/sql/171_listing_revision.sql
-- db: writer
-- phase: expand
--
-- One change number per listing row. `marketplace_user_listings.revision` moves
-- forward whenever a write changes what a buyer sees of the listing (quantity,
-- price, status, identity, condition facets, the external product it stands
-- for), and stays where it is for a write that changes nothing of that.
-- Numbers come from `public.marketplace_listing_revision_seq`, so every change
-- of one listing is a higher number than the change before it, and two
-- concurrent writers of one row cannot both hold the newest number.
--
-- The rule lives in the database: a `before insert or update` trigger takes the
-- number on an insert whatever the statement named, and on an update when one of
-- the seventeen tracked columns `is distinct from` its old value. An update that
-- names a higher number itself keeps it, for the writer that takes the number
-- instead of the trigger; an update that names a lower one is refused.
--
-- Expand-only: a sequence, a defaulted column, one function and one trigger.
-- The column default is what numbers the rows already in the table, so the file
-- needs no pass over them. `nextval` is a volatile default: PostgreSQL gives the
-- stored rows their own number by rewriting the table, which it does holding an
-- exclusive lock on it. Run it while the listing writes are quiet; `lock_timeout`
-- makes a busy table a refusal this run can repeat rather than a queue behind the
-- job holding the table. Adds no index: nothing here reads by revision.
-- Safe to run twice — every statement is guarded, and a run over an applied schema
-- changes no number.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/171_listing_revision.sql
--
-- Undo: scripts/sql-reverts/171_listing_revision.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create sequence if not exists public.marketplace_listing_revision_seq;

-- The default numbers the rows the table already holds; no update follows it.
alter table public.marketplace_user_listings
  add column if not exists revision bigint not null default nextval('public.marketplace_listing_revision_seq');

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

drop trigger if exists marketplace_user_listings_revision_trg on public.marketplace_user_listings;

-- PostgreSQL runs the row triggers of one kind on one table in trigger-name order. This
-- name sorts after marketplace_user_listings_ct_identity_trg (144), which fires on the
-- same statements, so the number is taken from the row as that one leaves it. The only
-- other row trigger here, marketplace_user_listings_audit_trg, is an after one, so it
-- sees the number this one wrote.
create trigger marketplace_user_listings_revision_trg
  before insert or update on public.marketplace_user_listings
  for each row execute function public.marketplace_listing_revision_bump();

commit;
