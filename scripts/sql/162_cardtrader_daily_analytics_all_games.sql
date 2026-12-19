-- scripts/sql/162_cardtrader_daily_analytics_all_games.sql
-- db: every-game
-- phase: expand
--
-- Bring the `CT lowest ask` card-page graph series (`cardtrader_blueprint_daily_analytics`)
-- to every non-Pokemon CardTrader game database (`pokoin_magic`, `pokoin_yugioh`,
-- `pokoin_one_piece`, `pokoin_lorcana`, `pokoin_flesh_and_blood`, `pokoin_digimon`,
-- `pokoin_dragon_ball_super`, `pokoin_vanguard`, `pokoin_star_wars`, `pokoin_union_arena`,
-- `pokoin_riftbound`, `pokoin_gundam`, `pokoin_sorcery`, `pokoin_palworld`,
-- `pokoin_cyberpunk`).
--
-- Compact 7-column schema with a single `(blueprint_id, observed_day)` PK index
-- (`fillfactor = 100`) matching `catalog-api`'s `LISTED_SQL` access pattern — ~60%
-- smaller heap and ~65% less index storage than the legacy Pokemon table.
-- Safe to run on `pokoin_marketplace` (no-op: `CREATE TABLE IF NOT EXISTS` preserves
-- Pokemon's table and the function guard skips `pokoin_marketplace`).
--
-- Apply on nespc writer across all 15 satellite CardTrader DBs:
--   for db in pokoin_magic pokoin_yugioh pokoin_flesh_and_blood pokoin_digimon \
--     pokoin_dragon_ball_super pokoin_vanguard pokoin_one_piece pokoin_lorcana \
--     pokoin_star_wars pokoin_union_arena pokoin_riftbound pokoin_gundam \
--     pokoin_sorcery pokoin_palworld pokoin_cyberpunk; do
--     docker exec -i pokoin-marketplace-postgres-15t psql -U pokoin_marketplace -d "$db" \
--       -v ON_ERROR_STOP=1 < scripts/sql/162_cardtrader_daily_analytics_all_games.sql
--   done
--
-- Undo: scripts/sql-reverts/162_cardtrader_daily_analytics_all_games.revert.sql

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.cardtrader_blueprint_daily_analytics (
  blueprint_id bigint not null,
  observed_day date not null,
  min_price_pkn numeric not null,
  listing_count integer not null default 0,
  listed_quantity integer not null default 0,
  seller_count integer not null default 0,
  refreshed_at timestamp with time zone not null default now(),
  constraint cardtrader_blueprint_daily_analytics_pkey
    primary key (blueprint_id, observed_day)
) with (fillfactor = 100);

do $$
begin
  if current_database() <> 'pokoin_marketplace' then
    execute $fn$
      create or replace function public.refresh_cardtrader_blueprint_daily_analytics(
        target_day date default current_date - 1
      )
      returns integer
      language plpgsql
      security definer
      set search_path = public
      as $body$
      declare
        refreshed_count integer;
        v_day date := coalesce(target_day, current_date - 1);
      begin
        perform set_config('statement_timeout', '120s', true);
        perform set_config('lock_timeout', '5s', true);

        insert into public.cardtrader_blueprint_daily_analytics (
          blueprint_id,
          observed_day,
          min_price_pkn,
          listing_count,
          listed_quantity,
          seller_count,
          refreshed_at
        )
        select
          cache.blueprint_id,
          v_day,
          cache.cheapest_price_pkn,
          greatest(coalesce(cache.eligible_listing_count, 0), 0)::integer,
          greatest(coalesce(cache.eligible_quantity, 0), 0)::integer,
          0::integer,
          now()
        from public.cardtrader_blueprint_listing_cache cache
        where cache.blueprint_id is not null
          and cache.cheapest_price_pkn > 0
          and cache.eligible_listing_count > 0
        on conflict (blueprint_id, observed_day) do update set
          min_price_pkn = excluded.min_price_pkn,
          listing_count = excluded.listing_count,
          listed_quantity = excluded.listed_quantity,
          seller_count = excluded.seller_count,
          refreshed_at = excluded.refreshed_at;

        get diagnostics refreshed_count = row_count;
        return coalesce(refreshed_count, 0);
      end;
      $body$;
    $fn$;
  end if;

  if exists (select 1 from pg_roles where rolname = 'pokoin_jobs') then
    grant select, insert, update, delete on public.cardtrader_blueprint_daily_analytics to pokoin_jobs;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_read') then
    grant select on public.cardtrader_blueprint_daily_analytics to pokoin_api_read;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_write') then
    grant select on public.cardtrader_blueprint_daily_analytics to pokoin_api_write;
  end if;
end $$;

commit;
