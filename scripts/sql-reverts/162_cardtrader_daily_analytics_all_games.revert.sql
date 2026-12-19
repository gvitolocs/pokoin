-- scripts/sql-reverts/162_cardtrader_daily_analytics_all_games.revert.sql
-- reverts: scripts/sql/162_cardtrader_daily_analytics_all_games.sql
-- db: every-game
-- destructive: drops public.cardtrader_blueprint_daily_analytics and its refresh function in satellite game databases (no-op on pokoin_marketplace)

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$
begin
  if current_database() <> 'pokoin_marketplace' then
    drop function if exists public.refresh_cardtrader_blueprint_daily_analytics(date);
    drop table if exists public.cardtrader_blueprint_daily_analytics;
  end if;
end $$;

commit;
