-- scripts/sql/170_cardtrader_seller_stock_pg19.sql
-- db: writer
-- phase: expand
--
-- PostgreSQL 19 partitioned CardTrader daily seller stock table, instant
-- seller-lookup view/functions, and autovacuum tuning on legacy snapshots.
-- Expand-only: adds a new partitioned table, view, and functions, and tunes
-- storage parameters on cardtrader_market_listing_snapshots.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.cardtrader_seller_stock_daily (
    snapshot_date                date        not null,
    seller_id                    bigint      not null,
    username                     text        not null,
    country_code                 text        not null default '',
    user_type                    text        not null default '',
    can_sell_via_hub             boolean     not null default false,
    can_sell_sealed_with_ct_zero boolean     not null default false,
    game_id                      smallint    not null,
    listing_count                integer     not null check (listing_count >= 0),
    total_quantity               bigint      not null check (total_quantity >= 0),
    unique_blueprints            integer     not null check (unique_blueprints >= 0),
    asking_total_cents           bigint      not null check (asking_total_cents >= 0),
    market_floor_cents           bigint      not null check (market_floor_cents >= 0),
    sole_seller_listings         integer     not null default 0 check (sole_seller_listings >= 0),
    sole_seller_asking_cents     bigint      not null default 0 check (sole_seller_asking_cents >= 0),
    top_items                    jsonb       not null default '[]'::jsonb,
    refreshed_at                 timestamptz not null default now(),
    primary key (snapshot_date, seller_id, game_id)
) partition by range (snapshot_date);

create index if not exists cardtrader_seller_stock_daily_uname_lower_idx
    on public.cardtrader_seller_stock_daily (lower(username), snapshot_date desc);

create index if not exists cardtrader_seller_stock_daily_uname_trgm_idx
    on public.cardtrader_seller_stock_daily using gin (username gin_trgm_ops);

create index if not exists cardtrader_seller_stock_daily_game_ask_idx
    on public.cardtrader_seller_stock_daily (game_id, asking_total_cents desc);

create index if not exists cardtrader_seller_stock_daily_country_game_idx
    on public.cardtrader_seller_stock_daily (country_code, game_id, asking_total_cents desc);

create or replace function public.ensure_cardtrader_seller_stock_partition(p_date date)
returns text
language plpgsql
as $$
declare
    month_start date := date_trunc('month', p_date)::date;
    month_end   date := (date_trunc('month', p_date) + interval '1 month')::date;
    part_name   text := format('cardtrader_seller_stock_daily_%s', to_char(month_start, 'YYYY_MM'));
begin
    if to_regclass(format('public.%I', part_name)) is null then
        execute format(
            'create table public.%I partition of public.cardtrader_seller_stock_daily
             for values from (%L) to (%L)
             with (autovacuum_vacuum_scale_factor = 0.05, autovacuum_analyze_scale_factor = 0.02)',
            part_name, month_start, month_end
        );
    end if;
    return part_name;
end;
$$;

create or replace view public.cardtrader_seller_stock_latest as
with latest as (
    select max(snapshot_date) as d from public.cardtrader_seller_stock_daily
)
select s.*
from public.cardtrader_seller_stock_daily s
join latest l on s.snapshot_date = l.d;

create or replace function public.lookup_cardtrader_seller(p_query text)
returns table (
    snapshot_date          date,
    seller_id              bigint,
    username               text,
    country_code           text,
    user_type              text,
    can_sell_via_hub       boolean,
    game_id                smallint,
    listing_count          integer,
    total_quantity         bigint,
    unique_blueprints      integer,
    asking_eur             numeric(14,2),
    market_floor_eur       numeric(14,2),
    sole_seller_listings   integer,
    sole_seller_asking_eur numeric(14,2),
    top_items              jsonb
)
language sql
stable
as $$
    with latest as (
        select max(snapshot_date) as d from public.cardtrader_seller_stock_daily
    )
    select
        s.snapshot_date,
        s.seller_id,
        s.username,
        s.country_code,
        s.user_type,
        s.can_sell_via_hub,
        s.game_id,
        s.listing_count,
        s.total_quantity,
        s.unique_blueprints,
        round(s.asking_total_cents::numeric / 100.0, 2) as asking_eur,
        round(s.market_floor_cents::numeric / 100.0, 2) as market_floor_eur,
        s.sole_seller_listings,
        round(s.sole_seller_asking_cents::numeric / 100.0, 2) as sole_seller_asking_eur,
        s.top_items
    from public.cardtrader_seller_stock_daily s
    join latest l on s.snapshot_date = l.d
    where (p_query ~ '^[0-9]+$' and s.seller_id = p_query::bigint)
       or lower(s.username) = lower(trim(p_query))
    order by s.asking_total_cents desc;
$$;

alter table public.cardtrader_market_listing_snapshots
    set (autovacuum_vacuum_scale_factor = 0.05, autovacuum_analyze_scale_factor = 0.02);

commit;

-- Online index (run outside a transaction block):
--   create index concurrently if not exists cardtrader_market_listing_snapshots_seller_name_lc_idx
--     on public.cardtrader_market_listing_snapshots (lower(seller_account_name), last_seen_at desc);
