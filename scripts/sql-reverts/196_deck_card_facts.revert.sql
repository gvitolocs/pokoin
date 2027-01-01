-- reverts: scripts/sql/196_deck_card_facts.sql
-- db: writer
-- destructive: drops public.deck_card_facts and its rule_key index.
--
-- Revert only after removing readers and the deck-card-facts job. Re-applying
-- 196 restores an empty table that the next job run fills again.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop table if exists public.deck_card_facts;

commit;
