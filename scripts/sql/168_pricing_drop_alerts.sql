-- scripts/sql/168_pricing_drop_alerts.sql
-- db: writer
-- phase: expand
--
-- Daily repricing price-drop alerts (>=10% single-day drop during `pricing-groups-daily`).
-- Each row records one listing whose price was lowered by at least 10% during a daily
-- pricing-group run, batched into a single Poko chat alert card per seller per run so
-- the seller can review and click Keep or Restore old price.
-- Expand-only: adds a new table, never touches existing columns.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.seller_pricing_drop_alerts (
  id                uuid        primary key default gen_random_uuid(),
  seller_uid        text        not null,
  batch_id          text        not null,
  group_id          text        not null,
  group_name        text        not null default '',
  strategy_id       text        not null default '',
  strategy_name     text        not null default '',
  listing_id        uuid        not null,
  card_id           text        not null default '',
  marketplace_game  text        not null default 'pokemon',
  card_name         text        not null default '',
  set_name          text        not null default '',
  card_image_url    text        not null default '',
  condition         text        not null default 'NM',
  language          text        not null default 'EN',
  old_price_pkn     numeric     not null,
  new_price_pkn     numeric     not null,
  drop_pct          numeric     not null,
  status            text        not null default 'pending'
    check (status in ('pending', 'kept', 'restored')),
  notified_event_id text        not null default '',
  notified_at       timestamptz,
  decided_at        timestamptz,
  created_at        timestamptz not null default now(),
  updated_at        timestamptz not null default now()
);

create index if not exists idx_pricing_drop_alerts_seller_status
  on public.seller_pricing_drop_alerts (seller_uid, status, created_at desc);

create index if not exists idx_pricing_drop_alerts_batch
  on public.seller_pricing_drop_alerts (seller_uid, batch_id);

commit;
