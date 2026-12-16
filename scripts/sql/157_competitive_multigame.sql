-- db: writer
-- phase: expand
-- Multi-TCG competitive support for all Limitless TCGs (One Piece, Digimon,
-- Gundam, Dragon Ball Super, Lorcana, Star Wars: Unlimited, Battle Spirits Saga,
-- Riftbound, and Pokemon). Purely additive: existing Pokemon rows default to
-- game_id = 'pokemon' and keep their existing primary keys.

ALTER TABLE public.limitless_players
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_tournaments
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_tournament_standings
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_decks
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_deck_core_cards
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_deck_results
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_deck_players
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_decklists
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_decklist_cards
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_sets
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_cards
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon',
    ADD COLUMN IF NOT EXISTS marketplace_path text,
    ADD COLUMN IF NOT EXISTS image_url text;

ALTER TABLE public.limitless_public_posts
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_tools
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

ALTER TABLE public.limitless_public_meta
    ADD COLUMN IF NOT EXISTS game_id text NOT NULL DEFAULT 'pokemon';

CREATE INDEX IF NOT EXISTS limitless_players_game_points_idx
    ON public.limitless_players (game_id, ((raw ->> 'points')::integer) DESC NULLS LAST, player_id);

CREATE INDEX IF NOT EXISTS limitless_public_tournaments_game_status_date_idx
    ON public.limitless_public_tournaments (game_id, (raw ->> 'status'), tournament_date DESC NULLS LAST, player_count DESC);

CREATE INDEX IF NOT EXISTS limitless_public_tournament_standings_game_tourn_idx
    ON public.limitless_public_tournament_standings (game_id, tournament_id, "placing");

CREATE INDEX IF NOT EXISTS limitless_public_decks_game_rank_idx
    ON public.limitless_public_decks (game_id, rank NULLS LAST, points DESC);

CREATE INDEX IF NOT EXISTS limitless_public_deck_core_cards_game_deck_idx
    ON public.limitless_public_deck_core_cards (game_id, deck_id);

CREATE INDEX IF NOT EXISTS limitless_public_deck_results_game_deck_idx
    ON public.limitless_public_deck_results (game_id, deck_id, tournament_date DESC NULLS LAST);

CREATE INDEX IF NOT EXISTS limitless_public_deck_players_game_deck_idx
    ON public.limitless_public_deck_players (game_id, deck_id);

CREATE INDEX IF NOT EXISTS limitless_public_decklists_game_tourn_idx
    ON public.limitless_public_decklists (game_id, tournament_id);

CREATE INDEX IF NOT EXISTS limitless_public_decklists_game_deck_idx
    ON public.limitless_public_decklists (game_id, deck_id);

CREATE INDEX IF NOT EXISTS limitless_public_decklist_cards_game_list_idx
    ON public.limitless_public_decklist_cards (game_id, decklist_id);

CREATE INDEX IF NOT EXISTS limitless_public_sets_game_release_idx
    ON public.limitless_public_sets (game_id, release_date DESC NULLS LAST, set_code);

CREATE INDEX IF NOT EXISTS limitless_public_cards_game_set_num_idx
    ON public.limitless_public_cards (game_id, upper(set_code), normalized_number);

CREATE INDEX IF NOT EXISTS limitless_public_posts_game_idx
    ON public.limitless_public_posts (game_id, published_date DESC NULLS LAST);

CREATE INDEX IF NOT EXISTS limitless_public_tools_game_idx
    ON public.limitless_public_tools (game_id, tool_id);

CREATE INDEX IF NOT EXISTS limitless_public_meta_game_idx
    ON public.limitless_public_meta (game_id, key);
