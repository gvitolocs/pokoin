-- reverts: scripts/sql/157_competitive_multigame.sql
-- db: writer
-- destructive: removes multi-game game_id, marketplace_path, and image_url columns and indexes added by 157_competitive_multigame.sql

DO $$
BEGIN
    IF pg_is_in_recovery() THEN
        RAISE EXCEPTION 'Refusing to run revert on a read replica';
    END IF;
END $$;

DROP INDEX IF EXISTS public.limitless_players_game_points_idx;
DROP INDEX IF EXISTS public.limitless_public_tournaments_game_status_date_idx;
DROP INDEX IF EXISTS public.limitless_public_tournament_standings_game_tourn_idx;
DROP INDEX IF EXISTS public.limitless_public_decks_game_rank_idx;
DROP INDEX IF EXISTS public.limitless_public_deck_core_cards_game_deck_idx;
DROP INDEX IF EXISTS public.limitless_public_deck_results_game_deck_idx;
DROP INDEX IF EXISTS public.limitless_public_deck_players_game_deck_idx;
DROP INDEX IF EXISTS public.limitless_public_decklists_game_tourn_idx;
DROP INDEX IF EXISTS public.limitless_public_decklists_game_deck_idx;
DROP INDEX IF EXISTS public.limitless_public_decklist_cards_game_list_idx;
DROP INDEX IF EXISTS public.limitless_public_sets_game_release_idx;
DROP INDEX IF EXISTS public.limitless_public_cards_game_set_num_idx;
DROP INDEX IF EXISTS public.limitless_public_posts_game_idx;
DROP INDEX IF EXISTS public.limitless_public_tools_game_idx;
DROP INDEX IF EXISTS public.limitless_public_meta_game_idx;

ALTER TABLE public.limitless_players DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_tournaments DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_tournament_standings DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_decks DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_deck_core_cards DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_deck_results DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_deck_players DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_decklists DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_decklist_cards DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_sets DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_cards
    DROP COLUMN IF EXISTS image_url,
    DROP COLUMN IF EXISTS marketplace_path,
    DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_posts DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_tools DROP COLUMN IF EXISTS game_id;
ALTER TABLE public.limitless_public_meta DROP COLUMN IF EXISTS game_id;
