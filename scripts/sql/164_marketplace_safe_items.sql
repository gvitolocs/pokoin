-- scripts/sql/164_marketplace_safe_items.sql
-- db: writer
-- phase: expand
--
-- Dedicated Trade Safe table (`public.marketplace_safe_items`) for live
-- peer-to-peer trading and card valuation, kept completely separate from
-- `marketplace_user_listings` (for sale) and Firestore `user_card_collections`
-- (personal keeper collection).
--
-- Apply on nespc writer (`pokoin_marketplace` only):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace \
--     -v ON_ERROR_STOP=1 < scripts/sql/164_marketplace_safe_items.sql

begin;
set local lock_timeout = '3s';

create table if not exists public.marketplace_safe_items (
  id uuid primary key default gen_random_uuid(),
  owner_uid text not null,
  card_id text not null,
  blueprint_id text not null default '',
  marketplace_game text not null default 'pokemon',
  card_name text not null default '',
  set_name text not null default '',
  collector_number text not null default '',
  card_image_url text not null default '',
  condition text not null default 'NM',
  language text not null default 'EN',
  foil_state text not null default 'standard',
  reverse boolean not null default false,
  first_edition boolean not null default false,
  signed boolean not null default false,
  altered boolean not null default false,
  graded boolean not null default false,
  grading_company text,
  grade text,
  certification_id text,
  quantity integer not null default 1 check (quantity > 0),
  trade_value_pkn numeric check (trade_value_pkn is null or trade_value_pkn >= 0),
  notes text not null default '',
  source text not null default 'manual',
  source_scan_batch_id uuid,
  source_scan_item_id uuid,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create index if not exists marketplace_safe_items_owner_idx
  on public.marketplace_safe_items (owner_uid, updated_at desc);

create unique index if not exists marketplace_safe_items_scan_item_uidx
  on public.marketplace_safe_items (source_scan_item_id)
  where source_scan_item_id is not null;

commit;
