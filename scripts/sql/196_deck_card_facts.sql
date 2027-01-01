-- scripts/sql/196_deck_card_facts.sql
-- db: writer
-- phase: expand
--
-- Playable card facts for the deck builder, keyed by (game_id, card_id).
-- Filled by the `deck-card-facts` job from the daily TCGCSV snapshot and
-- read by GET /api/deck-cards?game=<id>. Expand-only and idempotent.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.deck_card_facts (
  game_id    text        not null,
  card_id    bigint      not null,
  rule_key   text        not null,
  rule_name  text        not null,
  kind       text        not null default '',
  cost       numeric,
  colors     text[]      not null default '{}',
  stats      jsonb       not null default '{}'::jsonb,
  source     text        not null default '',
  updated_at timestamptz not null default now(),
  primary key (game_id, card_id)
);

create index if not exists deck_card_facts_game_rule_key_idx
  on public.deck_card_facts (game_id, rule_key);

comment on table public.deck_card_facts is
  'Deck-builder card facts per game and printing: rule grouping, kind, cost, colours, compact stats, and match source.';
comment on column public.deck_card_facts.rule_key is
  'Shared by every printing of one playable card.';
comment on column public.deck_card_facts.rule_name is
  'Name counted by copy-limit rules.';
comment on column public.deck_card_facts.source is
  'How the printing matched a snapshot product: link, number_name, or name.';

do $$ begin
  if exists (select 1 from pg_roles where rolname = 'pokoin_migrator') then
    alter table public.deck_card_facts owner to pokoin_migrator;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_jobs') then
    grant select, insert, update, delete on public.deck_card_facts to pokoin_jobs;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_write') then
    grant select on public.deck_card_facts to pokoin_api_write;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_read') then
    grant select on public.deck_card_facts to pokoin_api_read;
  end if;
end $$;

commit;
