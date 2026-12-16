-- scripts/sql/155_finalize_cardtrader_daily_market_refresh_day.sql
-- db: writer
-- phase: expand
--
-- Migration 153 added an ownership guard on `public.refresh_cardtrader_sold_daily(date)`
-- that refuses a full rebuild (`null`) whenever `pokoin-cardtrader-sold` owns any day in
-- `public.cardtrader_sold_daily_owner`. However, `finalize_cardtrader_daily_market_refresh`
-- still called `refresh_cardtrader_sold_daily(null)`, causing the Oracle nightly refresh
-- to fail and roll back before `refresh_cardtrader_blueprint_daily_analytics(v_day)`
-- (stalling the `CT lowest ask` chart series after 2026-12-03).
--
-- Passing `v_day` lets the migration 153 guard return 0 for engine-owned days while still
-- updating `cardtrader_blueprint_daily_analytics`, `marketplace_blueprint_price_summary`,
-- and `marketplace_hot_blueprints` every night.
--
-- Apply on nezopt writer (`pokoin_marketplace` only):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/155_finalize_cardtrader_daily_market_refresh_day.sql
--
-- Undo: scripts/sql-reverts/155_finalize_cardtrader_daily_market_refresh_day.revert.sql

begin;

create or replace function public.finalize_cardtrader_daily_market_refresh(
  p_provider text default 'cardtrader'::text,
  p_removed_day date default (current_date - 1),
  p_imported_at timestamp with time zone default now()
)
returns table(cache_refreshed_count integer, analytics_count integer, price_summary_count integer)
language plpgsql
security definer
set search_path to 'public'
set statement_timeout to '0'
as $function$
declare
  v_provider text := coalesce(nullif(trim(p_provider), ''), 'cardtrader');
  v_day date := coalesce(p_removed_day, current_date - 1);
begin
  perform set_config('statement_timeout', '0', true);

  select public.refresh_cardtrader_blueprint_listing_cache(v_provider, '[]'::jsonb, p_imported_at)
  into cache_refreshed_count;

  perform public.annotate_cardtrader_removed_sale_observations(v_day);
  perform public.cardtrader_reclassify_vacation_vanished_sellers(v_provider, v_day);
  -- 103: whole-store withdrawals (7-day window) are not sales.
  perform public.cardtrader_reclassify_store_withdrawals(v_provider, v_day);
  -- 153/155: day-scoped call defers to pokoin-cardtrader-sold for engine-owned days
  -- instead of tripping the null-argument full-rebuild guard.
  perform public.refresh_cardtrader_sold_daily(v_day);

  select public.refresh_cardtrader_blueprint_daily_analytics(v_day)
  into analytics_count;

  select public.refresh_marketplace_blueprint_price_summary(null)
  into price_summary_count;

  perform public.refresh_marketplace_hot_blueprints();

  return next;
end;
$function$;

commit;
