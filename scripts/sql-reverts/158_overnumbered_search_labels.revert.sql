-- scripts/sql-reverts/158_overnumbered_search_labels.revert.sql
-- reverts: scripts/sql/158_overnumbered_search_labels.sql
-- db: writer
-- destructive: drops overnumbered search-label trigger and helper functions; existing search_text tokens remain harmless until next projection refresh

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop trigger if exists marketplace_search_candidates_apply_search_labels
  on public.marketplace_search_candidates;
drop function if exists public.marketplace_search_candidates_apply_search_labels();
drop function if exists public.marketplace_append_search_labels(text, text);
drop function if exists public.marketplace_overnumbered_search_labels(text, text, text, text);
drop function if exists public.marketplace_is_overnumbered_number(text);

commit;
