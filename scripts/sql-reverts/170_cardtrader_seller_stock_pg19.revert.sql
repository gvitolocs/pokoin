-- reverts: scripts/sql/170_cardtrader_seller_stock_pg19.sql
-- db: writer
-- destructive: drops public.cardtrader_seller_stock_daily (and all its monthly
-- partitions), its lookup view/functions, and resets autovacuum overrides on
-- cardtrader_market_listing_snapshots; raw .ctb books and CTIX files on disk
-- remain intact so the table can be rebuilt via load-cardtrader-seller-stock.sh.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop function if exists public.lookup_cardtrader_seller(text);
drop view if exists public.cardtrader_seller_stock_latest;
drop function if exists public.ensure_cardtrader_seller_stock_partition(date);
drop table if exists public.cardtrader_seller_stock_daily cascade;

alter table public.cardtrader_market_listing_snapshots
    reset (autovacuum_vacuum_scale_factor, autovacuum_analyze_scale_factor);

commit;
