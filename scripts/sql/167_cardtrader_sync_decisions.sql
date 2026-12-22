-- scripts/sql/167_cardtrader_sync_decisions.sql
-- db: writer
-- phase: expand
--
-- Ask-and-remember decisions for CardTrader reconcile (docs/CARDTRADER_SELLER_SYNC.md).
-- Each row is one undecided (or decided) CT product a seller must choose to keep on
-- CardTrader only, import into Pokoin, or remove from CardTrader. The reconcile job
-- no longer force-imports CT-only products nor auto-destroys off-sale ones: it records
-- a `pending` row here and sends ONE batched Poko prompt, then honours the remembered
-- `decision` on every later sync. Expand-only: adds a new table, never touches existing
-- columns, so it may run before or after the code that reads it.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.cardtrader_sync_decisions (
  seller_uid           text        not null,
  ct_product_id        text        not null,
  blueprint_id         text        not null default '',
  pokoin_card_id       text        not null default '',
  marketplace_game     text        not null default 'pokemon',
  card_name            text        not null default '',
  set_name             text        not null default '',
  card_image_url       text        not null default '',
  condition            text        not null default 'NM',
  language             text        not null default 'EN',
  ct_quantity          integer     not null default 0,
  ct_price_pkn         numeric     not null default 0,
  sealed               boolean     not null default false,
  mismatch_kind        text        not null default 'ct_only'
    check (mismatch_kind in ('ct_only','off_sale_on_pokoin')),
  existing_listing_id  uuid,
  decision             text        not null default 'pending'
    check (decision in ('pending','import_to_pokoin','keep_ct_only','remove_from_ct')),
  resolved_at          timestamptz,
  notified_event_id    text        not null default '',
  notified_at          timestamptz,
  first_seen_at        timestamptz not null default now(),
  last_seen_at         timestamptz not null default now(),
  decided_at           timestamptz,
  updated_at           timestamptz not null default now(),
  primary key (seller_uid, ct_product_id)
);

create index if not exists idx_ct_sync_decisions_seller_state
  on public.cardtrader_sync_decisions (seller_uid, decision, notified_at);

commit;