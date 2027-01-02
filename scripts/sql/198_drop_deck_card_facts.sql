-- scripts/sql/198_drop_deck_card_facts.sql
-- db: writer
-- phase: contract
-- destructive: drops public.deck_card_facts (196), which was never filled; deck_card_lists (197) took its place.
--
-- Apply it once every server runs a release that reads deck_card_lists: the older release answers
-- /api/deck-cards from this table.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
  if to_regclass('public.deck_card_lists') is null then
    raise exception 'public.deck_card_lists is missing: apply 197 first';
  end if;
  if to_regclass('public.deck_card_facts') is not null and exists (select 1 from public.deck_card_facts) then
    raise exception 'public.deck_card_facts holds rows: look at them before dropping it';
  end if;
end $$;

drop table if exists public.deck_card_facts;

commit;
