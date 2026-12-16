-- scripts/sql/156_competitive_limitless_v2.sql
-- db: writer
-- phase: expand
-- Undo: scripts/sql-reverts/156_competitive_limitless_v2.revert.sql

-- Competitive Limitless v2: full normalized storage for Limitless TCG fullscrape
-- (decklist headers, sets, competitive cards, blog posts, tools, site metadata)
-- plus read-optimized indexes for pokoin-rust on the Pi replica.

BEGIN;

CREATE TABLE IF NOT EXISTS public.limitless_public_decklists (
    decklist_id text PRIMARY KEY,
    tournament_id text,
    tournament_name text,
    tournament_date date,
    deck_id text,
    deck_name text,
    player_id text,
    player_name text,
    country text,
    "placing" integer,
    format text,
    lang text NOT NULL DEFAULT 'en',
    is_jp boolean NOT NULL DEFAULT false,
    price_usd numeric(10, 2),
    price_eur numeric(10, 2),
    source_url text,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.limitless_public_sets (
    set_code text PRIMARY KEY,
    name text NOT NULL,
    era text,
    release_date date,
    card_count integer NOT NULL DEFAULT 0,
    playability_pct numeric(6, 2),
    usd_total numeric(12, 2),
    eur_total numeric(12, 2),
    symbol_key text,
    source_url text,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.limitless_public_cards (
    card_id text PRIMARY KEY,
    set_code text NOT NULL,
    set_name text,
    collector_number text NOT NULL,
    normalized_number text NOT NULL,
    name text NOT NULL,
    supertype text,
    card_type text,
    hp integer,
    rarity text,
    usd_price numeric(10, 2),
    eur_price numeric(10, 2),
    scan_key text,
    marketplace_card_id bigint,
    source_url text,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.limitless_public_posts (
    slug text PRIMARY KEY,
    title text NOT NULL,
    excerpt text,
    author text,
    published_date date,
    thumbnail_key text,
    source_url text,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.limitless_public_tools (
    tool_id text PRIMARY KEY,
    name text NOT NULL,
    blurb text,
    image_key text,
    source_url text,
    raw jsonb NOT NULL DEFAULT '{}'::jsonb,
    imported_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.limitless_public_meta (
    key text PRIMARY KEY,
    value jsonb NOT NULL DEFAULT '{}'::jsonb,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS limitless_public_tournaments_status_date_idx
    ON public.limitless_public_tournaments ((raw->>'status'), tournament_date DESC NULLS LAST, player_count DESC);

CREATE INDEX IF NOT EXISTS limitless_public_tournament_standings_player_idx
    ON public.limitless_public_tournament_standings (player_id, tournament_id)
    WHERE player_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS limitless_public_tournament_standings_list_idx
    ON public.limitless_public_tournament_standings (decklist_id)
    WHERE decklist_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS limitless_public_decklists_tournament_idx
    ON public.limitless_public_decklists (tournament_id, "placing" NULLS LAST, decklist_id);

CREATE INDEX IF NOT EXISTS limitless_public_decklists_deck_idx
    ON public.limitless_public_decklists (deck_id, tournament_date DESC NULLS LAST, "placing" NULLS LAST);

CREATE INDEX IF NOT EXISTS limitless_public_decklists_player_idx
    ON public.limitless_public_decklists (player_id)
    WHERE player_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS limitless_public_decklist_cards_set_num_idx
    ON public.limitless_public_decklist_cards (upper(set_code), collector_number);

CREATE INDEX IF NOT EXISTS limitless_public_cards_set_num_idx
    ON public.limitless_public_cards (upper(set_code), normalized_number);

CREATE INDEX IF NOT EXISTS limitless_public_cards_name_idx
    ON public.limitless_public_cards (lower(name));

CREATE INDEX IF NOT EXISTS limitless_public_cards_marketplace_idx
    ON public.limitless_public_cards (marketplace_card_id)
    WHERE marketplace_card_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS limitless_public_posts_date_idx
    ON public.limitless_public_posts (published_date DESC NULLS LAST);

CREATE INDEX IF NOT EXISTS limitless_players_points_idx
    ON public.limitless_players ((((raw->>'points')::integer)) DESC NULLS LAST, player_id);

-- Grant SELECT to any read roles that already exist in this cluster.
DO $$
DECLARE
    role_name text;
BEGIN
    FOREACH role_name IN ARRAY ARRAY['pokoin_api_read', 'pokoin_read', 'pokoin_jobs'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format('GRANT SELECT ON public.limitless_public_decklists, public.limitless_public_sets, public.limitless_public_cards, public.limitless_public_posts, public.limitless_public_tools, public.limitless_public_meta TO %I', role_name);
        END IF;
    END LOOP;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'pokoin_jobs') THEN
        EXECUTE 'GRANT INSERT, UPDATE, DELETE ON public.limitless_public_decklists, public.limitless_public_sets, public.limitless_public_cards, public.limitless_public_posts, public.limitless_public_tools, public.limitless_public_meta TO pokoin_jobs';
    END IF;
END $$;

COMMIT;
