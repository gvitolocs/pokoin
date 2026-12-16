-- scripts/sql-reverts/155_finalize_cardtrader_daily_market_refresh_day.revert.sql
-- reverts: scripts/sql/155_finalize_cardtrader_daily_market_refresh_day.sql
-- db: writer
-- destructive: restores finalize_cardtrader_daily_market_refresh to call refresh_cardtrader_sold_daily(null) instead of v_day

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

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
  -- Full rebuild: corrections and delayed attribution can touch any day.
  perform public.refresh_cardtrader_sold_daily(null);

  select public.refresh_cardtrader_blueprint_daily_analytics(v_day)
  into analytics_count;

  select public.refresh_marketplace_blueprint_price_summary(null)
  into price_summary_count;

  perform public.refresh_marketplace_hot_blueprints();

  return next;
end;
$function$;

commit;
