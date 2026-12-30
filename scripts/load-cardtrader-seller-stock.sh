#!/usr/bin/env bash
# High-throughput PostgreSQL 19 COPY loader for cardtrader_seller_stock_daily.
# Reads seller-index.ctix via `ctbook pg-copy` and bulk-loads via COPY FROM STDIN
# into a TEMP staging table, then performs one set-based upsert into the target
# monthly partition (zero WAL bloat, ~250ms for ~30,000 rows).
set -euo pipefail

BOOKS_DIR="${1:?usage: $0 <listing-books-dir> <YYYY-MM-DD>}"
SNAPSHOT_DATE="${2:?usage: $0 <listing-books-dir> <YYYY-MM-DD>}"
CTBOOK_BIN="${POKOIN_CTBOOK_BIN:-/home/nes/services/pokoin-cardtrader/current/ctbook}"
PG_CONTAINER="${POKOIN_PG_CONTAINER:-pokoin-marketplace-postgres-15t}"
PG_DB="${POKOIN_PG_DB:-pokoin_marketplace}"

if [[ ! -x "$CTBOOK_BIN" ]]; then
  echo "load-cardtrader-seller-stock: ctbook not executable: $CTBOOK_BIN" >&2
  exit 127
fi
if [[ ! -f "$BOOKS_DIR/seller-index.ctix" ]]; then
  echo "load-cardtrader-seller-stock: missing $BOOKS_DIR/seller-index.ctix" >&2
  exit 1
fi

PG_USER="${POKOIN_PG_USER:-$(docker exec "$PG_CONTAINER" printenv POSTGRES_USER)}"

{
  cat <<SQL
BEGIN;
SELECT public.ensure_cardtrader_seller_stock_partition('${SNAPSHOT_DATE}'::date);
CREATE TEMP TABLE _ct_seller_stock_stage (
    snapshot_date               date,
    seller_id                   bigint,
    username                    text,
    country_code                text,
    user_type                   text,
    can_sell_via_hub            boolean,
    can_sell_sealed_with_ct_zero boolean,
    game_id                     smallint,
    listing_count               integer,
    total_quantity              bigint,
    unique_blueprints           integer,
    asking_total_cents          bigint,
    market_floor_cents          bigint,
    sole_seller_listings        integer,
    sole_seller_asking_cents    bigint,
    top_items                   jsonb
) ON COMMIT DROP;
COPY _ct_seller_stock_stage FROM STDIN;
SQL
  "$CTBOOK_BIN" pg-copy "$BOOKS_DIR" --date "$SNAPSHOT_DATE"
  cat <<'SQL'
\.
INSERT INTO public.cardtrader_seller_stock_daily (
    snapshot_date, seller_id, username, country_code, user_type,
    can_sell_via_hub, can_sell_sealed_with_ct_zero, game_id,
    listing_count, total_quantity, unique_blueprints,
    asking_total_cents, market_floor_cents,
    sole_seller_listings, sole_seller_asking_cents, top_items, refreshed_at
)
SELECT
    snapshot_date, seller_id, username, country_code, user_type,
    can_sell_via_hub, can_sell_sealed_with_ct_zero, game_id,
    listing_count, total_quantity, unique_blueprints,
    asking_total_cents, market_floor_cents,
    sole_seller_listings, sole_seller_asking_cents, top_items, now()
FROM _ct_seller_stock_stage
ON CONFLICT (snapshot_date, seller_id, game_id) DO UPDATE SET
    username                     = EXCLUDED.username,
    country_code                 = EXCLUDED.country_code,
    user_type                    = EXCLUDED.user_type,
    can_sell_via_hub             = EXCLUDED.can_sell_via_hub,
    can_sell_sealed_with_ct_zero = EXCLUDED.can_sell_sealed_with_ct_zero,
    listing_count                = EXCLUDED.listing_count,
    total_quantity               = EXCLUDED.total_quantity,
    unique_blueprints            = EXCLUDED.unique_blueprints,
    asking_total_cents           = EXCLUDED.asking_total_cents,
    market_floor_cents           = EXCLUDED.market_floor_cents,
    sole_seller_listings         = EXCLUDED.sole_seller_listings,
    sole_seller_asking_cents     = EXCLUDED.sole_seller_asking_cents,
    top_items                    = EXCLUDED.top_items,
    refreshed_at                 = now();
COMMIT;
ANALYZE public.cardtrader_seller_stock_daily;
SQL
} | docker exec -i "$PG_CONTAINER" psql -v ON_ERROR_STOP=1 -U "$PG_USER" -d "$PG_DB" -q
