-- Written with the migration (2026-12-16); never run on production, at most on a throwaway copy.
-- reverts: scripts/sql/156_competitive_limitless_v2.sql
-- db: writer
-- destructive: drops the six additive competitive v2 tables (limitless_public_decklists, limitless_public_sets, limitless_public_cards, limitless_public_posts, limitless_public_tools, limitless_public_meta) and the new read indexes; prior limitless_* tables and marketplace catalog tables remain untouched.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop index if exists public.limitless_players_points_idx;
drop index if exists public.limitless_public_tournament_standings_list_idx;
drop index if exists public.limitless_public_tournament_standings_player_idx;
drop index if exists public.limitless_public_tournaments_status_date_idx;
drop index if exists public.limitless_public_decklist_cards_set_num_idx;

drop table if exists public.limitless_public_meta;
drop table if exists public.limitless_public_tools;
drop table if exists public.limitless_public_posts;
drop table if exists public.limitless_public_cards;
drop table if exists public.limitless_public_sets;
drop table if exists public.limitless_public_decklists;

commit;
