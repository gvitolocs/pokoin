//! A zero-only pricer strategy against a real Postgres: the live CardTrader
//! book answers it from the offers whose seller ships through CardTrader Zero
//! (`raw_metadata → user → can_sell_via_hub`), the price store never does, and
//! a card with no such offer gets no number at all.
//!
//! ```text
//! docker run -d --rm --name pokoin-zero-floor-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55483:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55483/postgres \
//!   cargo test -p pokoin-external --test zero_only_floor_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. It drops and
//! recreates the tables it touches: a throwaway database only.

use pokoin_external::db::DbPools;
use pokoin_external::price_check::{self, parse_items, ReadOpts};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;

/// The book and the floor's own tables, plus the CardTrader ask → PKN function
/// production ships in the Oracle schema (this repository has no migration for
/// it, so the test states it: 1 PKN = €0.005).
const SCHEMA: &str = r#"
drop table if exists public.marketplace_search_candidates, public.marketplace_user_listings,
  public.cardtrader_facet_price_runs, public.cardtrader_facet_prices,
  public.cardtrader_seller_vacation, public.cardtrader_market_listing_snapshots cascade;
create or replace function public.marketplace_price_pkn_from_cardtrader(price numeric, price_cents integer, currency text)
returns numeric language sql immutable as $$
  select case when lower(coalesce(currency, 'EUR')) in ('eur', 'euro')
              then round(coalesce(price, price_cents::numeric / 100.0) * 200)
         end
$$;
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
create table public.cardtrader_seller_vacation (provider text, seller_account_id text, on_vacation boolean);
create table public.cardtrader_market_listing_snapshots (
  external_listing_id text, blueprint_id bigint, cardtrader_blueprint_id bigint,
  seller_account_id text, quantity integer, condition text, language text, price numeric,
  price_cents integer, currency text, seller_type text, properties jsonb, raw_metadata jsonb,
  last_seen_at timestamptz);
"#;

/// One blueprint (CardTrader 100 = public card 200): four Near Mint English
/// professional offers — 240 and 300 PKN direct, 360 and 420 through Zero — and
/// a cheaper Slightly Played Zero one that must never price the NM copy.
const BOOK: &str = r#"
insert into public.marketplace_search_candidates values (200, 100);
insert into public.cardtrader_market_listing_snapshots
  (external_listing_id, blueprint_id, seller_account_id, quantity, condition, language,
   price, price_cents, currency, seller_type, properties, raw_metadata, last_seen_at)
values
  ('l1', 100, 's1', 1, 'Near Mint', 'en', 1.20, 120, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": false}}'::jsonb, now()),
  ('l2', 100, 's2', 1, 'Near Mint', 'en', 1.50, 150, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": false}}'::jsonb, now()),
  ('l3', 100, 's3', 1, 'Near Mint', 'en', 1.80, 180, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}}'::jsonb, now()),
  ('l4', 100, 's4', 1, 'Near Mint', 'en', 2.10, 210, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}}'::jsonb, now()),
  ('l5', 100, 's5', 1, 'Slightly Played', 'en', 0.90, 90, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}}'::jsonb, now());
"#;

/// Offers the Zero floor must leave out for the reasons the general floor
/// already has, and never for a new one: an offer no dump saw for 3 days, a
/// private seller and a graded copy — all three flagged as shipping through
/// Zero. `n1` says nothing about the route: out of the Zero floor, into the
/// general one, where it is the cheapest ask on the card.
const OTHERS: &str = r#"
insert into public.cardtrader_market_listing_snapshots
  (external_listing_id, blueprint_id, seller_account_id, quantity, condition, language,
   price, price_cents, currency, seller_type, properties, raw_metadata, last_seen_at)
values
  ('n1', 100, 's6', 1, 'Near Mint', 'en', 0.50, 50, 'EUR', 'pro', '{}'::jsonb, '{"user": {}}'::jsonb, now()),
  ('n2', 100, 's7', 1, 'Near Mint', 'en', 0.60, 60, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}}'::jsonb, now() - interval '10 days'),
  ('n3', 100, 's8', 1, 'Near Mint', 'en', 0.70, 70, 'EUR', 'private', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}}'::jsonb, now()),
  ('n4', 100, 's9', 1, 'Near Mint', 'en', 0.80, 80, 'EUR', 'pro', '{}'::jsonb, '{"user": {"can_sell_via_hub": true}, "graded": true}'::jsonb, now());
"#;

#[tokio::test]
async fn a_zero_only_price_check_reads_only_the_offers_that_ship_through_zero() {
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
    sqlx::raw_sql(BOOK).execute(&pool).await.expect("book");
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let items = parse_items("200:NM:EN");
    let zero = ReadOpts {
        zero_only: true,
        ..ReadOpts::default()
    };
    let key = "200:NM:EN:";

    // A fresh price-store run answers an ordinary read, and it holds no
    // per-offer Zero data: such a comp claims no Zero offer.
    sqlx::raw_sql(
        "insert into public.cardtrader_facet_price_runs values ('pokemon', now());
         insert into public.cardtrader_facet_prices values ('pokemon', 200, 'EN', 'NM', false, false, 100, 3, 'pro');",
    )
    .execute(&pool)
    .await
    .expect("store rows");
    let stored = price_check::read_prices(&db, "pokemon", &items, "", None)
        .await
        .expect("read_prices");
    let comp: &Value = &stored[key];
    assert_eq!(
        comp["ctMatchedGrossPkn"],
        json!(80.0),
        "the stored floor, not the book's"
    );
    assert!(
        comp.get("ctMatchZero").is_none(),
        "a stored comp has no Zero data to report"
    );

    // The same page read for a zero-only strategy ignores the store and comes
    // back from the live book: the cheapest Zero ask of the exact copy, with
    // the count of Zero offers behind it. The general map is the whole book.
    let live = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("zero read");
    let comp: &Value = &live[key];
    assert_eq!(comp["ctZeroSource"], json!("live"));
    assert_eq!(
        comp["ctMatchZero"]["CLFE"]["grossPkn"],
        json!(340.0),
        "not the cheaper Slightly Played Zero ask"
    );
    assert_eq!(comp["ctMatchZero"]["CLFE"]["offers"], json!(2));
    assert_eq!(
        comp["ctMatch"]["CLFE"]["grossPkn"],
        json!(220.0),
        "every offer, Zero or not"
    );
    assert_eq!(comp["ctMatch"]["CLFE"]["offers"], json!(4));

    // With no store run at all both reads are live, and the two maps stay apart.
    sqlx::raw_sql("delete from public.cardtrader_facet_price_runs; delete from public.cardtrader_facet_prices;")
        .execute(&pool)
        .await
        .expect("clear store");
    let plain = price_check::read_prices(&db, "pokemon", &items, "", None)
        .await
        .expect("plain read");
    let comp: &Value = &plain[key];
    assert_eq!(comp["ctMatchedGrossPkn"], json!(220.0));
    assert_eq!(
        comp["ctCheapestGrossPkn"],
        json!(160.0),
        "any copy: the cheapest offer of the blueprint"
    );
    let zero_live = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("zero read");
    let comp: &Value = &zero_live[key];
    assert_eq!(comp["ctMatchZero"]["CLFE"]["grossPkn"], json!(340.0));
    assert_eq!(
        comp["ctMatchZero"][""]["grossPkn"],
        json!(160.0),
        "any copy, among the Zero sellers"
    );

    // Inverting every flag: the two asks that were direct are now the Zero ones.
    sqlx::raw_sql(
        "update public.cardtrader_market_listing_snapshots set raw_metadata = jsonb_set(
           raw_metadata, '{user,can_sell_via_hub}', to_jsonb((raw_metadata->'user'->>'can_sell_via_hub') <> 'true'))",
    )
    .execute(&pool)
    .await
    .expect("invert");
    let flipped = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("inverted read");
    let comp: &Value = &flipped[key];
    assert_eq!(comp["ctMatchZero"]["CLFE"]["grossPkn"], json!(220.0));
    assert_eq!(comp["ctMatchZero"]["CLFE"]["offers"], json!(2));

    // No Zero offer of the card: no entry at all, and the general floor stays
    // where it was — never read in the Zero map's place.
    sqlx::raw_sql(
        "update public.cardtrader_market_listing_snapshots set raw_metadata = jsonb_set(raw_metadata, '{user,can_sell_via_hub}', 'false'::jsonb)",
    )
    .execute(&pool)
    .await
    .expect("no zero");
    let bare = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("empty read");
    let comp: &Value = &bare[key];
    assert_eq!(
        comp["ctMatchZero"].as_object().expect("a map").len(),
        0,
        "no Zero offer: no entry"
    );
    assert_eq!(comp["ctMatch"]["CLFE"]["grossPkn"], json!(220.0));
    assert_eq!(comp["ctMatchedGrossPkn"], json!(220.0));

    // The Zero floor keeps every rule the general floor has, and gains none.
    sqlx::raw_sql(
        "update public.cardtrader_market_listing_snapshots set raw_metadata = jsonb_set(
           raw_metadata, '{user,can_sell_via_hub}', to_jsonb(external_listing_id in ('l3', 'l4')))",
    )
    .execute(&pool)
    .await
    .expect("restore flags");
    sqlx::raw_sql(OTHERS)
        .execute(&pool)
        .await
        .expect("other offers");
    let with_rules = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("flagged read");
    let comp: &Value = &with_rules[key];
    assert_eq!(
        comp["ctMatchZero"]["CLFE"]["grossPkn"],
        json!(340.0),
        "stale, private and graded offers are not a pro Zero offer"
    );
    assert_eq!(comp["ctMatchZero"]["CLFE"]["offers"], json!(2));
    assert_eq!(
        comp["ctMatchZeroNormal"]["CLFE"]["grossPkn"],
        json!(120.0),
        "private Zero offer n3 prices normal Zero while ignoring stale, graded and pro offers"
    );
    assert_eq!(comp["ctMatchZeroNormal"]["CLFE"]["offers"], json!(1));
    assert_eq!(
        comp["ctMatchZeroAll"]["CLFE"]["grossPkn"],
        json!(120.0),
        "Zero-all picks cheapest across pro (360) and normal (140)"
    );
    assert_eq!(comp["ctMatchZeroAll"]["CLFE"]["offers"], json!(3));
    assert_eq!(
        comp["ctMatch"]["CLFE"]["grossPkn"],
        json!(80.0),
        "the cheapest ask counts whatever its seller wrote"
    );
    assert_eq!(comp["ctMatch"]["CLFE"]["offers"], json!(5));

    // Excluding the seller's own CardTrader account skips their cheapest offers
    // so an undercut strategy prices against the next competitor, not itself.
    let ex_self = ReadOpts {
        zero_only: true,
        all_sellers: false,
        exclude_ct_sellers: vec!["s3".into(), "s8".into()],
        ..ReadOpts::default()
    };
    let without_self = price_check::read_prices_with(&db, "pokemon", &items, "", None, ex_self)
        .await
        .expect("exclude self read");
    let comp: &Value = &without_self[key];
    assert_eq!(
        comp["ctMatchZero"]["CLFE"]["grossPkn"],
        json!(400.0),
        "s3 (360) excluded: next pro Zero competitor s4 (420) wins"
    );
    assert_eq!(
        comp["ctMatchZeroAll"]["CLFE"]["grossPkn"],
        json!(400.0),
        "s3 and s8 excluded: next Zero competitor s4 (420) wins"
    );

    // A cheaper listing whose last_seen_at is from an earlier day's dump
    // (within 3 days, but older than this blueprint's latest snapshot) is a
    // vanished ghost and must not undercut currently-for-sale offers.
    sqlx::raw_sql(
        "insert into public.cardtrader_market_listing_snapshots
           (external_listing_id, blueprint_id, seller_account_id, quantity, condition, language,
            price, price_cents, currency, seller_type, properties, raw_metadata, last_seen_at)
         values
           ('ghost1', 100, 's99', 1, 'Near Mint', 'en', 0.10, 10, 'EUR', 'pro', '{}'::jsonb,
            '{\"user\": {\"can_sell_via_hub\": true}}'::jsonb, now() - interval '25 hours');",
    )
    .execute(&pool)
    .await
    .expect("ghost offer");
    let no_ghost = price_check::read_prices_with(&db, "pokemon", &items, "", None, zero.clone())
        .await
        .expect("no ghost read");
    let comp: &Value = &no_ghost[key];
    assert_eq!(
        comp["ctMatch"]["CLFE"]["grossPkn"],
        json!(80.0),
        "ghost1 (20 PKN, 25h older than blueprint's latest dump) is excluded"
    );
    assert_eq!(
        comp["ctMatchZeroAll"]["CLFE"]["grossPkn"],
        json!(120.0),
        "ghost1 is excluded from Zero-all too"
    );

    // Non-zero strategy with exclude_ct_sellers bypasses the pre-aggregated store
    // so a connected seller's own pro offer (s6 = 100 PKN) is excluded.
    sqlx::raw_sql(
        "insert into public.cardtrader_facet_price_runs values ('pokemon', now());
         insert into public.cardtrader_facet_prices values ('pokemon', 200, 'EN', 'NM', false, false, 100, 5, 'pro');",
    )
    .execute(&pool)
    .await
    .expect("refill store");
    let non_zero_ex_self = ReadOpts {
        zero_only: false,
        all_sellers: false,
        exclude_ct_sellers: vec!["s6".into()],
        ..ReadOpts::default()
    };
    let live_non_zero =
        price_check::read_prices_with(&db, "pokemon", &items, "", None, non_zero_ex_self)
            .await
            .expect("non-zero exclude self");
    assert_eq!(
        live_non_zero[key]["ctMatchedGrossPkn"],
        json!(220.0),
        "non-zero read with exclude_ct_sellers skips store and excludes own s6 (100 PKN)"
    );

    // Regression: CardTrader buyer-facing Safeguard (+€0.40 on €20.01-€30.00 asks)
    // must be stripped so a 1-cent undercut beats €22.40 buyer-facing at €21.99 ask
    // (+€0.40 Safeguard = €22.39 buyer-facing), never €22.39 ask (+€0.40 = €22.79).
    sqlx::raw_sql(
        r#"insert into public.marketplace_search_candidates values (255368, 127684);
         insert into public.cardtrader_market_listing_snapshots
           (external_listing_id, blueprint_id, seller_account_id, quantity, condition, language,
            price, price_cents, currency, seller_type, properties, raw_metadata, last_seen_at)
         values
           ('pimpi1', 127684, 's_pimpi', 1, 'Slightly Played', 'en', 22.40, 2240, 'EUR', 'normal', '{}'::jsonb,
            '{"user": {"can_sell_via_hub": true}}'::jsonb, now());"#,
    )
    .execute(&pool)
    .await
    .expect("pimpi offer");
    let sp_items = parse_items("255368:SP:EN");
    let sp_live = price_check::read_prices_with(&db, "pokemon", &sp_items, "", None, zero.clone())
        .await
        .expect("sp zero read");
    assert_eq!(
        sp_live["255368:SP:EN:"]["ctMatchZeroAll"]["CLFE"]["grossPkn"],
        json!(4400.0),
        "€22.40 buyer-facing minus €0.40 Safeguard = €22.00 (4400 PKN) seller ask"
    );
}
