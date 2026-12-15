//! A Cardmarket price-guide strategy against a real Postgres: the guide's own
//! trend prices the card, and the same rule gets nothing once the guide's last
//! run is older than it can be trusted (docs/PRICING.md "Price sources"; the
//! freshness bound is `CM_RUN_SQL`, the plan's words are `pricing::plan_explain`).
//!
//! ```text
//! docker run -d --rm --name pokoin-cardmarket-guide-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55483:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55483/postgres \
//!   cargo test -p pokoin-external --test pricer_cardmarket_guide_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. It drops and
//! recreates the tables it touches: a throwaway database only.

use pokoin_external::db::DbPools;
use pokoin_external::price_check::{self, parse_items};
use pokoin_external::pricing::{plan_explain, plan_row, strategy_comp, PlanOutcome};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;

const MIGRATION: &str = include_str!("../../../../scripts/sql/139_pricer_sources.sql");

const SCHEMA: &str = "
drop table if exists public.marketplace_search_candidates, public.marketplace_user_listings,
  public.cardtrader_facet_price_runs, public.cardtrader_facet_prices,
  public.cardtrader_blueprint_daily_analytics, public.cardtrader_sold_daily,
  public.cardtrader_pokemon_blueprints, public.pokoin_product_links, public.latest_prices,
  public.cardmarket_price_guide, public.cardmarket_price_guide_runs, public.fx_rates_daily,
  public.cardtrader_seller_vacation, public.cardtrader_market_listing_snapshots cascade;
create table public.marketplace_search_candidates (card_id bigint primary key, ct_id bigint);
create table public.marketplace_user_listings (
  card_id text not null, seller_uid text not null, status text not null default 'active',
  quantity_available integer not null default 1, price_pkn numeric not null default 0,
  marketplace_game text not null default 'pokemon');
create table public.cardtrader_facet_price_runs (game text primary key, refreshed_at timestamptz not null);
create table public.cardtrader_facet_prices (
  game text not null, card_id bigint not null, language text not null, condition text not null,
  foil boolean not null, first_edition boolean not null, min_pkn numeric not null,
  offers integer not null default 0, basis text not null);
create table public.cardtrader_blueprint_daily_analytics (
  blueprint_id bigint, observed_day date, refreshed_at timestamptz,
  min_price_pkn numeric, listing_count integer, listed_quantity integer, seller_count integer);
create table public.cardtrader_sold_daily (
  blueprint_id bigint, observed_day date, condition text, language text,
  reverse boolean, first_edition boolean, graded boolean, median_pkn numeric, sold_qty integer);
create table public.cardtrader_pokemon_blueprints (id bigint primary key, card_market_ids jsonb);
create table public.pokoin_product_links (card_id bigint, product_id bigint, game text, active boolean);
create table public.latest_prices (
  product_id bigint primary key, category_id integer, subtype text,
  market_price numeric, low_price numeric, mid_price numeric, snapshot_timestamp timestamptz);
create table public.cardtrader_seller_vacation (provider text, seller_account_id text, on_vacation boolean);
create table public.cardtrader_market_listing_snapshots (
  external_listing_id text, blueprint_id bigint, cardtrader_blueprint_id bigint,
  seller_account_id text, quantity integer, condition text, language text, price numeric,
  price_cents integer, currency text, seller_type text, properties jsonb, raw_metadata jsonb,
  last_seen_at timestamptz);
";

/// One Cardmarket product, one guide row: trend 1.23 EUR for the regular copy.
const DATA: &str = "
insert into public.marketplace_search_candidates values (200, 100);
insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn) values ('200', 'someone', 30);
insert into public.cardtrader_facet_price_runs values ('pokemon', now());
insert into public.cardtrader_pokemon_blueprints values (100, '[\"11\"]');
insert into public.cardmarket_price_guide (game, id_product, day, trend, trend_foil) values
  ('pokemon', 11, current_date, 1.23, 5.0);
insert into public.cardmarket_price_guide_runs values ('pokemon', current_date, 1, 1, 1);
";

/// Undercut Cardmarket's trend by 5 %, whole PKN, never below 1.
fn strategy() -> Value {
    json!({
        "source": "cardmarket", "basis": "trend", "action": "undercut", "amountPct": 5,
        "rounding": "integer", "minPkn": 1,
        "match": { "condition": true, "language": true, "finish": true, "firstEdition": true },
    })
}

fn today() -> String {
    pokoin_external::time_util::iso_from_ms(pokoin_external::time_util::now_ms())
        .get(..10)
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn a_guide_strategy_prices_until_the_guide_run_is_too_old() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect");
    sqlx::raw_sql(SCHEMA).execute(&pool).await.expect("schema");
    sqlx::raw_sql(MIGRATION)
        .execute(&pool)
        .await
        .expect("migration 139");
    sqlx::raw_sql(DATA).execute(&pool).await.expect("data");

    let db = DbPools::lazy(pool.clone(), pool.clone());
    let items = parse_items("200:NM:EN");
    let strategy = strategy();
    let row = json!({ "status": "active", "pricePkn": 300 });

    let prices = price_check::read_prices(&db, "pokemon", &items, "", None)
        .await
        .expect("read_prices");
    let comp: &Value = &prices["200:NM:EN:"];
    assert_eq!(comp["sourceStatus"]["cardmarket"], json!("available"));
    assert_eq!(comp["sources"]["cardmarket"]["asOf"], json!(today()));
    assert_eq!(
        comp["sources"]["cardmarket"]["trend"]["F"]["eur"],
        json!(1.23)
    );

    // 1.23 EUR is 246 PKN; 5 % under it, to whole PKN, is 234.
    assert_eq!(strategy_comp(comp, &strategy), Some(246.0));
    assert_eq!(
        plan_row(&row, Some(comp), &strategy),
        PlanOutcome::Change {
            current: 300.0,
            comp_pkn: 246.0,
            target: 234.0,
            activate: false
        }
    );
    let said = plan_explain(Some(comp), &strategy);
    assert_eq!(
        (said["referencePkn"].clone(), said["finalPkn"].clone()),
        (json!(246.0), json!(234.0))
    );
    assert_eq!(
        said["reason"],
        Value::Null,
        "a priced card has nothing to explain"
    );

    // A run older than the days the pricer trusts: the guide is not the
    // seller's price any more, so the row keeps no price and the desk is told
    // why — never Pokoin's ask read under a Cardmarket name.
    sqlx::raw_sql("update public.cardmarket_price_guide_runs set day = current_date - 10 where game = 'pokemon'")
        .execute(&pool)
        .await
        .expect("stale run");
    let prices = price_check::read_prices(&db, "pokemon", &items, "", None)
        .await
        .expect("read_prices");
    let comp: &Value = &prices["200:NM:EN:"];
    assert_eq!(comp["sourceStatus"]["cardmarket"], json!("unavailable"));
    assert!(
        comp["sources"].get("cardmarket").is_none(),
        "a stale guide attaches no numbers"
    );
    assert_eq!(
        comp["pokoinCheapestPkn"],
        json!(30.0),
        "the other sources of the comp are untouched"
    );
    assert_eq!(strategy_comp(comp, &strategy), None);
    assert_eq!(plan_row(&row, Some(comp), &strategy), PlanOutcome::NoComp);
    let said = plan_explain(Some(comp), &strategy);
    assert_eq!(
        (said["sourceStatus"].clone(), said["finalPkn"].clone()),
        (json!("unavailable"), Value::Null)
    );
    assert_eq!(
        said["reason"],
        json!("Cardmarket data is not available right now")
    );
}
