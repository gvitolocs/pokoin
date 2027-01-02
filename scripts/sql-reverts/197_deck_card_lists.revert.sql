-- reverts: scripts/sql/197_deck_card_lists.sql
-- db: writer
-- destructive: drops public.deck_card_lists; the next job run builds every list again.
--
-- Take the release that reads it back first. The older release reads deck_card_facts: undo 198 if it ran,
-- then run that release's job.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop table if exists public.deck_card_lists;

commit;
