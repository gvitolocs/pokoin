//! Related cards and products: a precomputed nearest-neighbour index.
//!
//! `pokoin-api job build-lists --kind=related` scores every single against
//! singles and every sealed/non-single product against products, storing the
//! best 12 as ready tile rows (`marketplace_page_snapshots`, kind `related`,
//! key = public card id), in JSON and `c1`. `/api/marketplace-card-page` adds
//! them as `related` (falling back to a live product query when a product has
//! no snapshot yet, or on satellite games) and `/api/marketplace-related?cardId=`
//! serves them alone; both are one primary-key read once precomputed.
//! `--kind=related-delta` rewrites only the items whose own row, price or
//! neighbours changed since the last build.
//!
//! The single-card score starts from the SPA's `scoreRelated` (market/src/seo.js)
//! and adds the catalogue facts the browser never had for the whole catalogue.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};
use sqlx::PgPool;

use pokoin_api_common::compact;
use pokoin_catalog_api::shared::{js, page_snapshot, react_card, react_sql};

/// Desk "Related cards" shows at most 12 tiles (Codevira D00005F).
pub const RELATED_MAX: usize = 12;

// scoreRelated (market/src/seo.js), unchanged.
const SAME_DEX: f32 = 8.0;
const SAME_SET: f32 = 5.0;
const SAME_NAME: f32 = 4.0;
const SAME_ARTIST: f32 = 3.0;
const SAME_RARITY: f32 = 2.0;
// Server-side additions.
/// Same CLIP same-artwork cluster (`pokoin_version_sets.version`).
const SAME_ARTWORK: f32 = 6.0;
/// Evolution line, approximated by adjacent National Pokédex numbers (the
/// catalogue has no evolution table): ±1 and ±2.
const DEX_STEP_1: f32 = 3.0;
const DEX_STEP_2: f32 = 1.5;
/// Same TCG era (`expansion_sort / ERA_SPAN`).
const SAME_ERA: f32 = 1.5;
/// Release proximity inside `RELEASE_WINDOW` of `expansion_sort`, linear.
const RELEASE_NEAR: f32 = 1.5;
/// Same title language (the expansion's print nationality).
const SAME_LANGUAGE: f32 = 1.5;
// Product-only features (sealed products and accessories).
const PRODUCT_SAME_SET: f32 = 8.0;
const SAME_PRODUCT_TYPE: f32 = 4.0;
const SAME_PRODUCT_FORM: f32 = 3.5;
const SAME_PRODUCT_CLASS: f32 = 2.0;
// Tie-breaks: smaller than any real feature.
const LISTED: f32 = 0.5;
const POPULAR: f32 = 0.4;

const ERA_SPAN: i32 = 5_000;
const RELEASE_WINDOW: f32 = 10_000.0;
/// A generator bucket larger than this (a prolific artist) proposes nobody;
/// its feature still scores candidates proposed by the other buckets.
const BUCKET_CAP: usize = 1_500;

/// True for sealed products, accessories, jumbo cards, and any non-standard
/// catalogue item whose `item_kind`/`product_type` is not a regular single card.
pub fn is_product_kind(item_kind: &str, product_type: &str) -> bool {
    let kind = item_kind.trim();
    let ptype = product_type.trim();
    let single_kind = kind.is_empty() || kind.eq_ignore_ascii_case("single");
    let card_type = ptype.is_empty() || ptype.eq_ignore_ascii_case("card");
    !(single_kind && card_type)
}

fn is_accessory(product_type: &str, name_lower: &str) -> bool {
    product_type.eq_ignore_ascii_case("accessory")
        || name_lower.contains("empty ")
        || name_lower.contains("divider")
        || name_lower.contains("sleeves")
        || name_lower.contains("binder")
        || name_lower.contains("playmat")
        || name_lower.contains("deck box")
        || name_lower.contains("portfolio")
        || name_lower.contains("album")
}

fn product_form(product_type: &str, name_lower: &str) -> &'static str {
    if name_lower.contains("elite trainer box") || name_lower.contains("etb") {
        if is_accessory(product_type, name_lower) {
            "empty_etb"
        } else {
            "elite_trainer_box"
        }
    } else if name_lower.contains("booster bundle") {
        "booster_bundle"
    } else if name_lower.contains("booster box") || product_type.eq_ignore_ascii_case("booster_box")
    {
        "booster_box"
    } else if name_lower.contains("build & battle") || name_lower.contains("build and battle") {
        "build_battle"
    } else if name_lower.contains("blister") {
        "blister"
    } else if name_lower.contains("booster pack")
        || product_type.eq_ignore_ascii_case("booster_pack")
    {
        "booster_pack"
    } else if name_lower.contains("tin") {
        "tin"
    } else if name_lower.contains("binder") || name_lower.contains("portfolio") {
        "binder"
    } else if name_lower.contains("sleeves") {
        "sleeves"
    } else if name_lower.contains("playmat") {
        "playmat"
    } else if name_lower.contains("deck box") {
        "deck_box"
    } else if product_type.eq_ignore_ascii_case("collection_box")
        || name_lower.contains("collection")
    {
        "collection_box"
    } else if product_type.eq_ignore_ascii_case("jumbo") {
        "jumbo"
    } else {
        ""
    }
}

#[derive(Debug, Clone, Default)]
pub struct Card {
    pub id: i64,
    pub name: String,
    pub set: String,
    pub rarity: String,
    pub artist: String,
    pub version: String,
    pub dex: i32,
    pub sort: i32,
    pub language: String,
    pub listed: bool,
    /// 0..=1.
    pub popularity: f32,
    pub is_product: bool,
    pub product_type: String,
}

pub fn score(a: &Card, b: &Card) -> f32 {
    if a.id == b.id || a.is_product != b.is_product {
        return 0.0;
    }
    if a.is_product {
        let mut s = 0.0;
        if !a.set.is_empty() && a.set == b.set {
            s += PRODUCT_SAME_SET;
        }
        if !a.product_type.is_empty() && a.product_type == b.product_type {
            s += SAME_PRODUCT_TYPE;
        }
        let form_a = product_form(&a.product_type, &a.name);
        let form_b = product_form(&b.product_type, &b.name);
        if !form_a.is_empty() && form_a == form_b {
            s += SAME_PRODUCT_FORM;
        }
        if is_accessory(&a.product_type, &a.name) == is_accessory(&b.product_type, &b.name) {
            s += SAME_PRODUCT_CLASS;
        }
        if a.sort > 0 && b.sort > 0 {
            if a.sort / ERA_SPAN == b.sort / ERA_SPAN {
                s += SAME_ERA;
            }
            s += RELEASE_NEAR * (1.0 - (a.sort - b.sort).abs() as f32 / RELEASE_WINDOW).max(0.0);
        }
        if !a.language.is_empty() && a.language == b.language {
            s += SAME_LANGUAGE;
        }
        if s <= 0.0 {
            return 0.0;
        }
        return s + if b.listed { LISTED } else { 0.0 } + POPULAR * b.popularity;
    }
    let mut s = 0.0;
    if a.dex > 0 && b.dex > 0 {
        s += match (a.dex - b.dex).abs() {
            0 => SAME_DEX,
            1 => DEX_STEP_1,
            2 => DEX_STEP_2,
            _ => 0.0,
        };
    }
    if !a.set.is_empty() && a.set == b.set {
        s += SAME_SET;
    }
    if !a.name.is_empty() && a.name == b.name {
        s += SAME_NAME;
    }
    if !a.artist.is_empty() && a.artist == b.artist {
        s += SAME_ARTIST;
    }
    if !a.rarity.is_empty() && a.rarity == b.rarity {
        s += SAME_RARITY;
    }
    if !a.version.is_empty() && a.version == b.version {
        s += SAME_ARTWORK;
    }
    if a.sort > 0 && b.sort > 0 {
        if a.sort / ERA_SPAN == b.sort / ERA_SPAN {
            s += SAME_ERA;
        }
        s += RELEASE_NEAR * (1.0 - (a.sort - b.sort).abs() as f32 / RELEASE_WINDOW).max(0.0);
    }
    if !a.language.is_empty() && a.language == b.language {
        s += SAME_LANGUAGE;
    }
    if s <= 0.0 {
        return 0.0;
    }
    s + if b.listed { LISTED } else { 0.0 } + POPULAR * b.popularity
}

fn buckets<K: std::hash::Hash + Eq>(
    cards: &[Card],
    key: impl Fn(&Card) -> Option<K>,
) -> HashMap<K, Vec<u32>> {
    let mut map: HashMap<K, Vec<u32>> = HashMap::new();
    for (i, card) in cards.iter().enumerate() {
        if let Some(k) = key(card) {
            map.entry(k).or_default().push(i as u32);
        }
    }
    map
}

/// The best [`RELATED_MAX`] neighbours of every card or product, best first,
/// as indexes into `cards`.
pub fn neighbours(cards: &[Card]) -> Vec<Vec<u32>> {
    let text = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let by_version = buckets(cards, |c| {
        (!c.is_product).then(|| text(&c.version)).flatten()
    });
    let by_name = buckets(cards, |c| (!c.is_product).then(|| text(&c.name)).flatten());
    let by_set = buckets(cards, |c| (!c.is_product).then(|| text(&c.set)).flatten());
    let by_artist = buckets(cards, |c| {
        (!c.is_product).then(|| text(&c.artist)).flatten()
    });
    let by_dex = buckets(cards, |c| (!c.is_product && c.dex > 0).then_some(c.dex));
    let by_prod_set = buckets(cards, |c| c.is_product.then(|| text(&c.set)).flatten());
    let by_prod_era_type = buckets(cards, |c| {
        (c.is_product && !c.product_type.is_empty())
            .then(|| (c.sort / ERA_SPAN, c.product_type.clone()))
    });
    let by_prod_era_form = buckets(cards, |c| {
        if !c.is_product {
            return None;
        }
        let form = product_form(&c.product_type, &c.name);
        (!form.is_empty()).then_some((c.sort / ERA_SPAN, form))
    });
    let by_prod_type = buckets(cards, |c| {
        c.is_product.then(|| text(&c.product_type)).flatten()
    });
    let mut seen = vec![u32::MAX; cards.len()];
    let mut scored: Vec<(f32, u32)> = Vec::new();
    let mut out = Vec::with_capacity(cards.len());
    for (i, card) in cards.iter().enumerate() {
        scored.clear();
        seen[i] = i as u32;
        let mut propose = |bucket: Option<&Vec<u32>>| -> usize {
            for &j in bucket
                .filter(|b| b.len() <= BUCKET_CAP)
                .into_iter()
                .flatten()
            {
                if seen[j as usize] != i as u32 {
                    seen[j as usize] = i as u32;
                    let s = score(card, &cards[j as usize]);
                    if s > 0.0 {
                        scored.push((s, j));
                    }
                }
            }
            scored.len()
        };
        if card.is_product {
            let mut found = propose(by_prod_set.get(&card.set));
            let era = card.sort / ERA_SPAN;
            let form = product_form(&card.product_type, &card.name);
            for e in era - 1..=era + 1 {
                if !card.product_type.is_empty() {
                    found = propose(by_prod_era_type.get(&(e, card.product_type.clone())));
                }
                if !form.is_empty() {
                    found = propose(by_prod_era_form.get(&(e, form)));
                }
            }
            if found < RELATED_MAX && !card.product_type.is_empty() {
                propose(by_prod_type.get(&card.product_type));
            }
        } else {
            propose(by_version.get(&card.version));
            propose(by_name.get(&card.name));
            propose(by_set.get(&card.set));
            propose(by_artist.get(&card.artist));
            if card.dex > 0 {
                for dex in card.dex - 2..=card.dex + 2 {
                    propose(by_dex.get(&dex));
                }
            }
        }
        // Total order: score, then the lower public id (stable across builds).
        scored.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| cards[a.1 as usize].id.cmp(&cards[b.1 as usize].id))
        });
        out.push(scored.iter().take(RELATED_MAX).map(|(_, j)| *j).collect());
    }
    out
}

type FeatureRow = (
    i64,
    String,
    String,
    String,
    String,
    String,
    Option<i32>,
    Option<i32>,
    f64,
    String,
    String,
    String,
);

/// Every single and sealed/non-single product with an image, with the features
/// [`score`] reads.
pub async fn load_cards(pool: &PgPool) -> anyhow::Result<Vec<Card>> {
    let rows: Vec<FeatureRow> = sqlx::query_as(
        "select c.card_id, lower(trim(coalesce(c.name, ''))), coalesce(c.set_name, ''), coalesce(c.rarity, ''),
                lower(trim(coalesce(nullif(c.artist, ''), c.illustrator, ''))), coalesce(c.version, ''),
                c.pokedex_num, c.expansion_sort, coalesce(c.search_weight, 0)::float8, coalesce(e.nationality, ''),
                coalesce(c.item_kind, 'single'), coalesce(c.product_type, 'card')
         from public.marketplace_search_candidates c
         left join (select name, min(nationality) as nationality from public.pokoin_pokemon_expansions group by name) e
           on e.name = c.set_name
         where coalesce(c.cdn_image_url, c.image_url) is not null
         order by c.card_id",
    )
    .fetch_all(pool)
    .await?;
    // Two joins, not one `on a or b`: the OR join is a nested loop (5 min on
    // nezopt), the union two index joins (0.2 s).
    let listed: HashSet<i64> = sqlx::query_scalar::<_, i64>(
        "with p as (
           select blueprint_id, pokoin_card_id from public.cheapest_homepage_cache_blueprint
           where provider in ('cardtrader', 'pokoin_native') and cheapest_price_pkn > 0
             and coalesce(eligible_listing_count, 0) > 0
         )
         select c.card_id from p join public.marketplace_search_candidates c on c.ct_id = p.blueprint_id
         union
         select c.card_id from p join public.marketplace_search_candidates c on c.card_id::text = p.pokoin_card_id",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let top = rows.iter().map(|r| r.8).fold(0.0_f64, f64::max).max(1e-9);
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                name,
                set,
                rarity,
                artist,
                version,
                dex,
                sort,
                weight,
                language,
                item_kind,
                product_type,
            )| {
                let is_product = is_product_kind(&item_kind, &product_type);
                Card {
                    listed: listed.contains(&id),
                    popularity: (weight.max(0.0) / top) as f32,
                    id,
                    name,
                    set,
                    rarity,
                    artist,
                    version,
                    dex: dex.unwrap_or(0),
                    sort: sort.unwrap_or(0),
                    language,
                    is_product,
                    product_type: product_type.trim().to_lowercase(),
                }
            },
        )
        .collect())
}

/// Cards whose own row or price changed after `since`.
pub async fn changed_since(pool: &PgPool, since: &str) -> anyhow::Result<HashSet<i64>> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select c.card_id from public.marketplace_search_candidates c
         where greatest(c.projected_at, c.imported_at) > $1::timestamptz
         union
         select c.card_id
         from public.cheapest_homepage_cache_blueprint p
         join public.marketplace_search_candidates c on c.ct_id = p.blueprint_id
         where p.updated_at > $1::timestamptz
         union
         select c.card_id
         from public.cheapest_homepage_cache_blueprint p
         join public.marketplace_search_candidates c on c.card_id::text = p.pokoin_card_id
         where p.updated_at > $1::timestamptz",
    )
    .bind(since)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

/// Tile rows in the list-snapshot `cards` shape (expansion-page row, daily
/// median where no ask, one key order), serialised, by public card id.
pub async fn tile_rows(
    pool: &PgPool,
    ids: &[i64],
    language: &HashMap<i64, &str>,
) -> anyhow::Result<HashMap<i64, String>> {
    let mut out = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(2_000) {
        let rows = react_sql::read_candidates_by_card_ids(pool, true, chunk).await?;
        let blueprints: Vec<i64> = rows
            .iter()
            .filter_map(|row| {
                let n = js::number(js::get(row, "ct_id"));
                (js::is_safe_integer(n) && n > 0.0).then_some(n as i64)
            })
            .collect();
        let (paths, cheapest, trends) = tokio::join!(
            react_sql::read_canonical_paths(pool, chunk),
            react_sql::read_cheapest_map(pool, true, chunk, &blueprints),
            pokoin_catalog_api::shared::sold_trends::read_sold_trends(pool, &blueprints),
        );
        let paths = paths?;
        let rows = react_sql::apply_canonical_and_cheapest(&rows, &paths, &cheapest);
        let rows = pokoin_catalog_api::shared::sold_trends::apply_sold_trends(
            &rows,
            &trends.unwrap_or_default(),
        );
        let mut cards = react_card::to_react_cards(&rows);
        for card in &mut cards {
            // The set desk stamps its print nationality on rows without one.
            let id = card_id(card);
            if js::string_or_empty(js::get(card, "nationality")).is_empty() {
                if let Some(print) = language.get(&id).filter(|p| !p.is_empty()) {
                    card["nationality"] = json!(print);
                }
            }
        }
        let mut body = json!({ "cards": cards });
        crate::lists::fill_medians(pool, &mut body).await;
        let body = crate::lists::canonical_rows(&body);
        for card in body
            .get("cards")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.insert(card_id(card), page_snapshot::text(card));
        }
    }
    Ok(out)
}

fn card_id(card: &Value) -> i64 {
    card.get("id")
        .or_else(|| card.get("card_id"))
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| v.as_i64())
        })
        .unwrap_or(0)
}

/// `/api/marketplace-related` body for one card.
pub fn related_bytes(card_id: &str, rows: &[String]) -> Vec<u8> {
    page_snapshot::Body::with_capacity(rows)
        .value("cardId", &json!(card_id))
        .rows("related", rows)
        .finish()
}

/// The stored `c1` of [`related_bytes`].
pub fn related_c1(card_id: &str, rows: &[String]) -> Vec<u8> {
    match serde_json::from_slice::<Value>(&related_bytes(card_id, rows)) {
        Ok(body) => compact::encode::encode_to_vec(&body),
        Err(_) => Vec::new(),
    }
}

fn card_from_primary(id: i64, primary: &Value) -> Card {
    let str_of = |key: &str| {
        primary
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let item_kind = str_of("item_kind");
    let product_type = str_of("product_type");
    Card {
        id,
        name: str_of("name").to_lowercase(),
        set: str_of("set_name"),
        sort: primary
            .get("expansion_sort")
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        is_product: is_product_kind(&item_kind, &product_type),
        product_type: product_type.to_lowercase(),
        ..Card::default()
    }
}

/// Live fallback for products that do not yet have a precomputed `related`
/// snapshot (or live on satellite games): queries candidate sibling products
/// in the same set and same product type, scores them with [`score`], and
/// returns the top [`RELATED_MAX`] packed tiles.
async fn live_related_products(
    pool: &PgPool,
    card_id: i64,
    primary: &Value,
    game: &str,
) -> Vec<Value> {
    let target = card_from_primary(card_id, primary);
    if !target.is_product {
        return Vec::new();
    }
    type CandRow = (i64, String, String, String, String, Option<i32>, f64);
    let rows: Vec<CandRow> = if game == "pokemon" {
        sqlx::query_as(
            "(select c.card_id, lower(trim(coalesce(c.name, ''))), coalesce(c.set_name, ''),
                     coalesce(c.item_kind, 'single'), coalesce(c.product_type, 'card'),
                     c.expansion_sort, coalesce(c.search_weight, 0)::float8
              from public.marketplace_search_candidates c
              where c.card_id <> $1
                and (coalesce(c.item_kind, 'single') <> 'single' or coalesce(c.product_type, 'card') <> 'card')
                and coalesce(c.cdn_image_url, c.image_url) is not null
                and $2 <> '' and c.set_name = $2
              order by coalesce(c.search_weight, 0) desc, c.card_id asc
              limit 36)
             union all
             (select c.card_id, lower(trim(coalesce(c.name, ''))), coalesce(c.set_name, ''),
                     coalesce(c.item_kind, 'single'), coalesce(c.product_type, 'card'),
                     c.expansion_sort, coalesce(c.search_weight, 0)::float8
              from public.marketplace_search_candidates c
              where c.card_id <> $1
                and (coalesce(c.item_kind, 'single') <> 'single' or coalesce(c.product_type, 'card') <> 'card')
                and coalesce(c.cdn_image_url, c.image_url) is not null
                and ($2 = '' or coalesce(c.set_name, '') <> $2)
                and ($3 = '' or lower(coalesce(c.product_type, '')) = $3)
              order by abs(coalesce(c.expansion_sort, 0) - $4) asc, coalesce(c.search_weight, 0) desc, c.card_id asc
              limit 36)",
        )
        .bind(card_id)
        .bind(&target.set)
        .bind(&target.product_type)
        .bind(target.sort)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    } else {
        sqlx::query_as(
            "(select c.card_id, lower(trim(coalesce(c.name, ''))), coalesce(c.set_name, ''),
                     coalesce(c.item_kind, 'single'), coalesce(c.product_type, 'card'),
                     null::int, coalesce(c.search_weight, 0)::float8
              from public.marketplace_search_candidates c
              where c.card_id <> $1
                and (coalesce(c.item_kind, 'single') <> 'single' or coalesce(c.product_type, 'card') <> 'card')
                and coalesce(c.cdn_image_url, c.image_url) is not null
                and $2 <> '' and c.set_name = $2
              order by coalesce(c.search_weight, 0) desc, c.card_id asc
              limit 36)
             union all
             (select c.card_id, lower(trim(coalesce(c.name, ''))), coalesce(c.set_name, ''),
                     coalesce(c.item_kind, 'single'), coalesce(c.product_type, 'card'),
                     null::int, coalesce(c.search_weight, 0)::float8
              from public.marketplace_search_candidates c
              where c.card_id <> $1
                and (coalesce(c.item_kind, 'single') <> 'single' or coalesce(c.product_type, 'card') <> 'card')
                and coalesce(c.cdn_image_url, c.image_url) is not null
                and ($2 = '' or coalesce(c.set_name, '') <> $2)
                and ($3 = '' or lower(coalesce(c.product_type, '')) = $3)
              order by coalesce(c.search_weight, 0) desc, c.card_id asc
              limit 36)",
        )
        .bind(card_id)
        .bind(&target.set)
        .bind(&target.product_type)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
    };
    if rows.is_empty() {
        return Vec::new();
    }
    let top = rows.iter().map(|r| r.6).fold(0.0_f64, f64::max).max(1e-9);
    let mut seen = HashSet::with_capacity(rows.len());
    let mut scored: Vec<(f32, i64)> = Vec::with_capacity(rows.len());
    for (id, name, set, item_kind, product_type, sort, weight) in rows {
        if !seen.insert(id) {
            continue;
        }
        let cand = Card {
            id,
            name,
            set,
            sort: sort.unwrap_or(0),
            popularity: (weight.max(0.0) / top) as f32,
            is_product: is_product_kind(&item_kind, &product_type),
            product_type: product_type.trim().to_lowercase(),
            ..Card::default()
        };
        let s = score(&target, &cand);
        if s > 0.0 {
            scored.push((s, id));
        }
    }
    scored.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let top_ids: Vec<i64> = scored
        .into_iter()
        .take(RELATED_MAX)
        .map(|(_, id)| id)
        .collect();
    if top_ids.is_empty() {
        return Vec::new();
    }
    match crate::catalog_api::cards(pool, &top_ids, game).await {
        Ok(packed) => packed.iter().map(pokoin_catalog::react_record).collect(),
        Err(_) => Vec::new(),
    }
}

async fn live_related_for_id(pool: &PgPool, card_id: i64, game: &str) -> Vec<Value> {
    match crate::catalog_api::cards(pool, &[card_id], game).await {
        Ok(mut rows) => match rows.pop() {
            Some(primary) => live_related_products(pool, card_id, &primary, game).await,
            None => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

/// The stored neighbours of one card or product, parsed for embedding in the
/// card page. Products without a snapshot yet (or on satellite games) fall back
/// to [`live_related_products`] so product desks never render an empty rail.
pub async fn for_card_page(pool: &PgPool, card_id: i64, game: &str) -> Vec<Value> {
    if game == "pokemon" {
        if let Some(page) = page_snapshot::read(
            pool,
            page_snapshot::RELATED,
            &card_id.to_string(),
            0,
            RELATED_MAX as i64,
            false,
        )
        .await
        {
            let mut rows: Vec<Value> = page
                .rows
                .iter()
                .filter_map(|row| serde_json::from_str(row).ok())
                .collect();
            if !rows.is_empty() {
                crate::catalog_api::stamp_pokemon_japanese(pool, &mut rows, game).await;
                return rows;
            }
        }
    }
    live_related_for_id(pool, card_id, game).await
}

/// Related tiles change when the daily build or a delta rewrites them.
const RELATED_CACHE: &str = "public, max-age=300, s-maxage=3600, stale-while-revalidate=86400";

/// `GET /api/marketplace-related?cardId=<public id>[&format=c1]`:
/// `{"cardId":"…","related":[tile rows]}`, at most 12, best first. An unknown
/// card or one without a snapshot answers an empty list (briefly cached).
pub async fn handler(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use crate::catalog_api;
    use axum::http::StatusCode;
    let p = catalog_api::params(&uri);
    let Some(id) = catalog_api::positive_id(
        p.get("cardId")
            .or_else(|| p.get("id"))
            .map(String::as_str)
            .unwrap_or(""),
    ) else {
        return catalog_api::response(
            StatusCode::BAD_REQUEST,
            json!({"error": "cardId is required (public marketplace id)."}),
            "",
        );
    };
    let game = crate::suggest::game_from(&headers, p.get("game").map(String::as_str));
    let Some(pool) = catalog_api::game_pool(&state, &game).await else {
        return catalog_api::response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "Marketplace database unavailable."}),
            "no-store",
        );
    };
    let wanted = catalog_api::wanted(&headers, &uri);
    let key = id.to_string();
    let page = if game == "pokemon" {
        page_snapshot::read(
            &pool,
            page_snapshot::RELATED,
            &key,
            0,
            RELATED_MAX as i64,
            wanted.c1(),
        )
        .await
    } else {
        None
    };
    let cors: Vec<(&str, &str)> = pokoin_api_common::http::READ_CORS.to_vec();
    match page {
        Some(page) => {
            let mut headers = cors;
            headers.push(("cache-control", RELATED_CACHE));
            compact::prebuilt(
                wanted,
                related_bytes(&key, &page.rows),
                page.c1.filter(|c| !c.is_empty()),
                &headers,
            )
        }
        None => {
            let live_rows: Vec<String> = live_related_for_id(&pool, id, &game)
                .await
                .iter()
                .map(page_snapshot::text)
                .collect();
            let mut headers = cors;
            headers.push(("cache-control", "public, max-age=60, s-maxage=300"));
            compact::prebuilt(wanted, related_bytes(&key, &live_rows), None, &headers)
        }
    }
}

/// Which cards a delta build rewrites: changed cards, cards showing a changed
/// card, and cards that have no snapshot yet.
pub fn affected(
    cards: &[Card],
    lists: &[Vec<u32>],
    changed: &HashSet<i64>,
    stored: &HashSet<i64>,
) -> Vec<usize> {
    (0..cards.len())
        .filter(|&i| {
            !stored.contains(&cards[i].id)
                || changed.contains(&cards[i].id)
                || lists[i]
                    .iter()
                    .any(|&j| changed.contains(&cards[j as usize].id))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prod(id: i64, name: &str, set: &str, product_type: &str, sort: i32) -> Card {
        Card {
            id,
            name: name.to_lowercase(),
            set: set.to_string(),
            sort,
            is_product: true,
            product_type: product_type.to_string(),
            ..Card::default()
        }
    }

    #[test]
    fn singles_and_products_never_mix_and_products_rank_same_set_sealed_first() {
        let single = Card {
            id: 1,
            name: "mewtwo".into(),
            set: "Destined Rivals".into(),
            dex: 150,
            sort: 20_000,
            is_product: false,
            product_type: "card".into(),
            ..Card::default()
        };
        let etb = prod(
            653994,
            "Destined Rivals Elite Trainer Box",
            "Destined Rivals",
            "booster_bundle",
            20_000,
        );
        let pc_etb = prod(
            654000,
            "Destined Rivals Pokémon Center Elite Trainer Box",
            "Destined Rivals",
            "booster_bundle",
            20_000,
        );
        let bundle = prod(
            654038,
            "Destined Rivals Booster Bundle",
            "Destined Rivals",
            "booster_bundle",
            20_000,
        );
        let empty_etb = prod(
            654022,
            "Destined Rivals: Empty Elite Trainer Box",
            "Destined Rivals",
            "accessory",
            20_000,
        );
        let other_etb = prod(
            718942,
            "Ascended Heroes Elite Trainer Box",
            "Ascended Heroes",
            "booster_bundle",
            20_500,
        );

        assert_eq!(score(&single, &etb), 0.0);
        assert_eq!(score(&etb, &single), 0.0);
        assert!(score(&etb, &pc_etb) > score(&etb, &bundle));
        assert!(score(&etb, &bundle) > score(&etb, &empty_etb));
        assert!(score(&etb, &other_etb) > 0.0);

        let all = vec![single, etb, pc_etb, bundle, empty_etb, other_etb];
        let lists = neighbours(&all);
        // Single only sees singles (none here).
        assert!(lists[0].is_empty());
        // Destined Rivals ETB sees PC ETB first, then Booster Bundle, then other sealed/accessories.
        let etb_ids: Vec<i64> = lists[1].iter().map(|&j| all[j as usize].id).collect();
        assert_eq!(etb_ids[0], 654000);
        assert_eq!(etb_ids[1], 654038);
        assert!(etb_ids.contains(&718942));
        assert!(!etb_ids.contains(&1));
    }

    #[test]
    fn is_product_kind_distinguishes_singles_from_products() {
        assert!(!is_product_kind("single", "card"));
        assert!(!is_product_kind("", ""));
        assert!(is_product_kind("product", "booster_bundle"));
        assert!(is_product_kind("product", "booster_box"));
        assert!(is_product_kind("single", "jumbo"));
    }
}
