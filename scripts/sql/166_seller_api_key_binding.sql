-- scripts/sql/166_seller_api_key_binding.sql
-- db: writer
-- phase: expand
--
-- Why this seller's row is on `public.seller_api_listing_keys`: `created` when
-- the connector call made the listing, `matched` when it pointed an item of
-- its own at a listing that already existed on the shelf (a CardTrader import,
-- a pushed copy). Inventory origin is provenance, so only a `created` binding
-- marks a row as the connector's own; a `matched` row keeps the channel that
-- really brought the card to Pokoin (docs/INVENTORY_ORIGIN.md).
--
-- Expand-only: the column defaults to `created`, which is what every writer of
-- that time did, and the backfill below corrects the historical matched rows.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.seller_api_listing_keys
  add column if not exists binding text not null default 'created'
    check (binding in ('created', 'matched'));

-- A matched row is recognised by what it points at and by when. A listing
-- CardRails created is inserted moments AFTER the key is claimed, so it is
-- never more than 10 seconds older than the key; a listing the call matched
-- predates the key by more than that, or is not a Pokoin listing at all.
update public.seller_api_listing_keys k
   set binding = 'matched'
  from public.marketplace_user_listings l
 where k.listing_id = l.id
   and (
     l.source <> 'pokoin_user_listing'
     or l.created_at < k.created_at - interval '10 seconds'
   );

commit;
