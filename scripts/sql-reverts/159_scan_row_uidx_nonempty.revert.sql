-- scripts/sql-reverts/159_scan_row_uidx_nonempty.revert.sql
-- reverts: scripts/sql/159_scan_row_uidx_nonempty.sql
-- db: writer
-- destructive: rebuilds marketplace_user_listings_scan_row_uidx back to migration 136 predicate without excluding empty source_listing_id

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop index if exists public.marketplace_user_listings_scan_row_uidx;

create unique index marketplace_user_listings_scan_row_uidx
  on public.marketplace_user_listings (source_listing_id)
  where source = 'pokoin_scan_batch'
    and source_listing_id not like 'ct:%';

commit;
