-- scripts/sql-reverts/171_listing_revision.revert.sql
-- reverts: scripts/sql/171_listing_revision.sql
-- db: writer
-- destructive: drops marketplace_user_listings.revision, its trigger and function, and
-- marketplace_listing_revision_seq; the listings themselves, their columns and their
-- ids are untouched, and nothing still running reads a change number

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- Trigger first (it depends on the function), then the function, then the column
-- the default pointed at, then the sequence itself.
drop trigger if exists marketplace_user_listings_revision_trg on public.marketplace_user_listings;
drop function if exists public.marketplace_listing_revision_bump();

alter table public.marketplace_user_listings
  drop column if exists revision;

drop sequence if exists public.marketplace_listing_revision_seq;

commit;
