-- scripts/sql/159_scan_row_uidx_nonempty.sql
-- db: writer
-- phase: contract
-- destructive: rebuilds partial unique index marketplace_user_listings_scan_row_uidx to exclude empty source_listing_id set by LEAVE_GROUP_SQL
--
-- Migration 136 excluded `ct:%` from `marketplace_user_listings_scan_row_uidx`
-- so identical scan copies can share one CardTrader product, but left `''`
-- covered by `not like 'ct:%'`. When two `pokoin_scan_batch` listings leave a
-- shared CardTrader product during repricing or edits, `LEAVE_GROUP_SQL` sets
-- `source_listing_id = ''` and the second update fails with a unique constraint
-- violation on `marketplace_user_listings_scan_row_uidx`.
--
-- Scan submit idempotency keys are always `scan:<item_id>` (non-empty), so
-- excluding `''` preserves submit deduplication while unblocking group leave.
--
-- Undo: scripts/sql-reverts/159_scan_row_uidx_nonempty.revert.sql

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop index if exists public.marketplace_user_listings_scan_row_uidx;

create unique index marketplace_user_listings_scan_row_uidx
  on public.marketplace_user_listings (source_listing_id)
  where source = 'pokoin_scan_batch'
    and source_listing_id <> ''
    and source_listing_id not like 'ct:%';

commit;
