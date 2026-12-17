-- 159: Allow empty source_listing_id when a pokoin_scan_batch listing leaves a
-- shared CardTrader product group (`listing_sync::LEAVE_GROUP_SQL` sets
-- `source_listing_id = ''`).
--
-- Migration 136 excluded `ct:%` from `marketplace_user_listings_scan_row_uidx`
-- so identical scan copies can share one CardTrader product, but left `''`
-- covered by `not like 'ct:%'`. When two `pokoin_scan_batch` listings leave a
-- shared CardTrader product during repricing or edits, the second update failed
-- with `duplicate key value violates unique constraint
-- marketplace_user_listings_scan_row_uidx`.
--
-- Scan submit idempotency keys are always `scan:<item_id>` (non-empty), so
-- excluding `''` keeps submit deduplication intact while unblocking group leave.

begin;

drop index if exists public.marketplace_user_listings_scan_row_uidx;

create unique index marketplace_user_listings_scan_row_uidx
  on public.marketplace_user_listings (source_listing_id)
  where source = 'pokoin_scan_batch'
    and source_listing_id <> ''
    and source_listing_id not like 'ct:%';

commit;
