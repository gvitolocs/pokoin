-- scripts/sql/197_deck_card_lists.sql
-- db: writer
-- phase: expand
--
-- One finished card list per game for the deck builder. `job deck-card-facts` packs it (format c1v2,
-- brotli 11) and GET /api/deck-cards?game=<id> hands the stored bytes out. 28 rows take the place of one
-- row per printing (196): nothing ever asked for less than a whole game. 198 drops that table once every
-- server reads this one. See docs/DECKS.md.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.deck_card_lists (
  game_id   text        primary key,
  version   text        not null,
  printings integer     not null,
  cards     integer     not null,
  body      bytea       not null,
  built_at  timestamptz not null default now()
);

-- The body is brotli already: a second compression only costs time.
alter table public.deck_card_lists alter column body set storage external;

comment on table public.deck_card_lists is
  'Deck-builder card list per game, packed by job deck-card-facts and served as stored by /api/deck-cards.';
comment on column public.deck_card_lists.version is
  'Hash of the content; a run that finds the same version writes nothing.';
comment on column public.deck_card_lists.printings is
  'Matched printings; a run with under 80% of them is refused.';
comment on column public.deck_card_lists.body is
  'c1v2 JSON, brotli quality 11.';

do $$ begin
  if exists (select 1 from pg_roles where rolname = 'pokoin_migrator') then
    alter table public.deck_card_lists owner to pokoin_migrator;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_jobs') then
    grant select, insert, update, delete on public.deck_card_lists to pokoin_jobs;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_write') then
    grant select on public.deck_card_lists to pokoin_api_write;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_read') then
    grant select on public.deck_card_lists to pokoin_api_read;
  end if;
end $$;

commit;
