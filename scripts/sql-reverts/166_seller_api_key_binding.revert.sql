-- Written after the apply (PH-V001, 2026-12-21); not run on production, at most on a throwaway copy.
-- reverts: scripts/sql/166_seller_api_key_binding.sql
-- db: writer
-- destructive: drops public.seller_api_listing_keys.binding, the connector-row
-- proof the inventory origin (docs/INVENTORY_ORIGIN.md), the grant's created-listing
-- count (docs/SELLER_API.md) and the unlist-created action read. No row is lost.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.seller_api_listing_keys
  drop constraint if exists seller_api_listing_keys_binding_check;

alter table public.seller_api_listing_keys
  drop column if exists binding;

commit;
