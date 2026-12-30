//! Fast seller-inverted index (`CTIX`) and columnar query engine for `.ctb` listing books.
//!
//! Builds a compact brotli-compressed inverted index (`seller-index.ctix`) in one
//! parallel zero-map columnar pass over all `<game>-<expansion>.ctb` books in a
//! nightly folder:
//! - Summary queries (`ctbook seller`, `ctbook sellers`, `ctbook pg-copy`) read
//!   only `seller-index.ctix` (~2-4 MB) in milliseconds across all 16 games.
//! - Full line-item queries (`ctbook seller --items`) follow the seller's
//!   `book_ids` posting list and decode ONLY the `.ctb` books that seller
//!   actually appears in (skipping 95%+ of the archive).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    brotli_compress, read_columnar, write_atomic, ColumnData, ColumnarBook, Error, Sellers,
    SELLERS_FILE,
};

pub const INDEX_MAGIC: &[u8; 4] = b"CTIX";
pub const INDEX_VERSION: u32 = 1;
pub const INDEX_HEADER_LEN: usize = 24;
pub const SELLER_INDEX_FILE: &str = "seller-index.ctix";
pub const TOP_ITEMS_PER_GAME: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BookEntry {
    pub game_id: u16,
    pub expansion_id: u32,
    pub file: String,
    pub blueprints: u32,
    pub listings: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopItem {
    pub blueprint_id: u64,
    pub name: String,
    pub expansion: String,
    pub condition: String,
    pub language: String,
    pub quantity: u32,
    pub unit_cents: i64,
    pub line_cents: i64,
    pub floor_unit_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SellerGameStats {
    pub game_id: u16,
    pub listing_count: u32,
    pub total_qty: u64,
    pub unique_blueprints: u32,
    pub asking_cents: i64,
    pub market_floor_cents: i64,
    pub sole_seller_listings: u32,
    pub sole_seller_asking_cents: i64,
    pub top_items: Vec<TopItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SellerRecord {
    pub seller_id: u64,
    pub username: String,
    pub country_code: String,
    pub user_type: String,
    pub can_sell_via_hub: bool,
    pub can_sell_sealed_with_ct_zero: bool,
    pub games: Vec<SellerGameStats>,
    /// Sorted unique indices into `SellerIndexFile.books` where this seller has active listings.
    pub book_ids: Vec<u32>,
}

impl SellerRecord {
    pub fn total_asking_cents(&self, game_filter: Option<u16>) -> i64 {
        self.games
            .iter()
            .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
            .map(|g| g.asking_cents)
            .sum()
    }

    pub fn total_floor_cents(&self, game_filter: Option<u16>) -> i64 {
        self.games
            .iter()
            .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
            .map(|g| g.market_floor_cents)
            .sum()
    }

    pub fn total_qty(&self, game_filter: Option<u16>) -> u64 {
        self.games
            .iter()
            .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
            .map(|g| g.total_qty)
            .sum()
    }

    pub fn total_listings(&self, game_filter: Option<u16>) -> u32 {
        self.games
            .iter()
            .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
            .map(|g| g.listing_count)
            .sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SellerIndexFile {
    pub version: u32,
    pub books: Vec<BookEntry>,
    pub sellers: Vec<SellerRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SellerItemDetail {
    pub game_id: u16,
    pub expansion_id: u32,
    pub blueprint_id: u64,
    pub name: String,
    pub expansion: String,
    pub condition: String,
    pub language: String,
    pub foil: bool,
    pub first_edition: bool,
    pub graded: bool,
    pub quantity: u32,
    pub unit_cents: i64,
    pub line_cents: i64,
    pub floor_unit_cents: i64,
    pub floor_line_cents: i64,
    pub other_floor_unit_cents: Option<i64>,
    pub sole_seller: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BucketSummary {
    pub key: String,
    pub listings: u32,
    pub total_qty: u64,
    pub asking_cents: i64,
    pub market_floor_cents: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SellerItemsReport {
    pub seller_id: u64,
    pub username: String,
    pub country_code: String,
    pub user_type: String,
    pub can_sell_via_hub: bool,
    pub can_sell_sealed_with_ct_zero: bool,
    pub books_scanned: usize,
    pub total_books_in_archive: usize,
    pub listing_count: u32,
    pub total_qty: u64,
    pub unique_blueprints: u32,
    pub asking_cents: i64,
    pub market_floor_cents: i64,
    pub market_capped_cents: i64,
    pub sole_seller_listings: u32,
    pub sole_seller_asking_cents: i64,
    pub by_game: Vec<BucketSummary>,
    pub by_condition: Vec<BucketSummary>,
    pub by_language: Vec<BucketSummary>,
    pub by_tier: Vec<BucketSummary>,
    pub items: Vec<SellerItemDetail>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlueprintListing {
    pub game_id: u16,
    pub expansion_id: u32,
    pub blueprint_id: u64,
    pub seller_id: u64,
    pub username: String,
    pub country_code: String,
    pub can_sell_via_hub: bool,
    pub name: String,
    pub expansion: String,
    pub condition: String,
    pub language: String,
    pub foil: bool,
    pub first_edition: bool,
    pub graded: bool,
    pub quantity: u32,
    pub unit_cents: i64,
    pub currency: String,
}

#[derive(Debug, Clone)]
struct SellerMeta {
    seller_id: u64,
    username: String,
    country_code: String,
    user_type: String,
    can_sell_via_hub: bool,
    can_sell_sealed_with_ct_zero: bool,
}

struct SellerRefTable {
    by_ref: Vec<Option<SellerMeta>>,
}

impl SellerRefTable {
    fn from_sellers(sellers: &Sellers) -> Self {
        let mut by_ref = Vec::with_capacity(sellers.len());
        for i in 0..sellers.len() {
            let meta = sellers
                .get(i as u64)
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                .and_then(|v| parse_seller_meta(&v));
            by_ref.push(meta);
        }
        Self { by_ref }
    }

    #[inline]
    fn get(&self, reference: u64) -> Option<&SellerMeta> {
        self.by_ref.get(reference as usize).and_then(Option::as_ref)
    }
}

fn parse_seller_meta(val: &Value) -> Option<SellerMeta> {
    let map = val.as_object()?;
    let seller_id = map
        .get("id")
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))?;
    let username = map
        .get("username")
        .or_else(|| map.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let country_code = map
        .get("country_code")
        .or_else(|| map.get("country"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let user_type = map
        .get("user_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let can_sell_via_hub = map
        .get("can_sell_via_hub")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let can_sell_sealed_with_ct_zero = map
        .get("can_sell_sealed_with_ct_zero")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(SellerMeta {
        seller_id,
        username,
        country_code,
        user_type,
        can_sell_via_hub,
        can_sell_sealed_with_ct_zero,
    })
}

#[derive(Default)]
struct InlineSellerCols {
    id: Option<usize>,
    username: Option<usize>,
    country_code: Option<usize>,
    user_type: Option<usize>,
    can_sell_via_hub: Option<usize>,
    can_sell_sealed: Option<usize>,
}

#[derive(Default)]
struct ShapePlan {
    all_cols: Vec<usize>,
    is_object: bool,
    user_seller_col: Option<usize>,
    user_inline: InlineSellerCols,
    quantity: Option<usize>,
    price_cents: Option<usize>,
    price_dot_cents: Option<usize>,
    price_currency: Option<usize>,
    price_dot_currency: Option<usize>,
    name_en: Option<usize>,
    expansion_name_en: Option<usize>,
    condition: Option<usize>,
    language: Option<usize>,
    foil: Option<usize>,
    first_edition: Option<usize>,
    graded: Option<usize>,
}

fn collect_all_cols(shape: &Value, out: &mut Vec<usize>) {
    match shape {
        Value::Number(n) => {
            if let Some(id) = n.as_u64() {
                out.push(id as usize);
            }
        }
        Value::Object(map) => {
            for child in map.values() {
                collect_all_cols(child, out);
            }
        }
        _ => {}
    }
}

fn col_of(map: &serde_json::Map<String, Value>, key: &str) -> Option<usize> {
    map.get(key).and_then(Value::as_u64).map(|n| n as usize)
}

impl ShapePlan {
    fn compile(shape: &Value, seller_columns: &HashSet<usize>) -> Self {
        let mut plan = Self::default();
        collect_all_cols(shape, &mut plan.all_cols);
        let Some(map) = shape.as_object() else {
            return plan;
        };
        plan.is_object = true;

        if let Some(u) = map.get("user") {
            if let Some(cid) = u.as_u64().map(|n| n as usize) {
                if seller_columns.contains(&cid) {
                    plan.user_seller_col = Some(cid);
                }
            } else if let Some(umap) = u.as_object() {
                plan.user_inline = InlineSellerCols {
                    id: col_of(umap, "id"),
                    username: col_of(umap, "username").or_else(|| col_of(umap, "name")),
                    country_code: col_of(umap, "country_code").or_else(|| col_of(umap, "country")),
                    user_type: col_of(umap, "user_type"),
                    can_sell_via_hub: col_of(umap, "can_sell_via_hub"),
                    can_sell_sealed: col_of(umap, "can_sell_sealed_with_ct_zero"),
                };
            }
        }

        plan.quantity = col_of(map, "quantity").or_else(|| col_of(map, "qty"));
        plan.price_cents = col_of(map, "price_cents");
        plan.price_currency = col_of(map, "price_currency").or_else(|| col_of(map, "currency"));
        if let Some(pmap) = map.get("price").and_then(Value::as_object) {
            plan.price_dot_cents = col_of(pmap, "cents");
            plan.price_dot_currency = col_of(pmap, "currency");
        }
        plan.name_en = col_of(map, "name_en").or_else(|| col_of(map, "name"));
        if let Some(emap) = map.get("expansion").and_then(Value::as_object) {
            plan.expansion_name_en = col_of(emap, "name_en").or_else(|| col_of(emap, "name"));
        }
        plan.graded = col_of(map, "graded");

        if let Some(props) = map.get("properties_hash").and_then(Value::as_object) {
            plan.condition = col_of(props, "condition");
            plan.first_edition = col_of(props, "first_edition");
            for (k, v) in props {
                let Some(cid) = v.as_u64().map(|n| n as usize) else {
                    continue;
                };
                if plan.language.is_none() && (k == "language" || k.ends_with("_language")) {
                    plan.language = Some(cid);
                }
                if plan.foil.is_none()
                    && (k == "foil"
                        || k.ends_with("_foil")
                        || k == "pokemon_reverse"
                        || k.ends_with("_reverse"))
                {
                    plan.foil = Some(cid);
                }
            }
        }
        plan
    }
}

#[inline]
fn col_str(columns: &[ColumnData], cursors: &[usize], col: Option<usize>) -> String {
    let Some(cid) = col else {
        return String::new();
    };
    let idx = cursors[cid];
    match columns.get(cid).and_then(|c| c.get_value(idx)) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

#[inline]
fn col_bool(columns: &[ColumnData], cursors: &[usize], col: Option<usize>) -> bool {
    let Some(cid) = col else {
        return false;
    };
    let idx = cursors[cid];
    match columns.get(cid).and_then(|c| c.get_value(idx)) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "yes" | "True"),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

#[inline]
fn col_i64(columns: &[ColumnData], cursors: &[usize], col: Option<usize>) -> Option<i64> {
    let cid = col?;
    columns.get(cid)?.get_i64(cursors[cid])
}

#[inline]
fn col_u64(columns: &[ColumnData], cursors: &[usize], col: Option<usize>) -> Option<u64> {
    let cid = col?;
    columns.get(cid)?.get_u64(cursors[cid])
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct FacetKey {
    condition: String,
    language: String,
    foil: bool,
    first_edition: bool,
    graded: bool,
}

#[derive(Debug, Clone)]
struct FacetFloor {
    cheapest_cents: i64,
    cheapest_seller_id: u64,
    second_cents: Option<i64>,
    distinct_sellers: u32,
}

struct ScannedListing {
    seller_id: u64,
    seller_ref: Option<u64>,
    inline_meta: Option<SellerMeta>,
    name: String,
    expansion: String,
    facet: FacetKey,
    quantity: u32,
    unit_cents: i64,
    currency: String,
}

fn scan_blueprint_listings<F>(
    book: &ColumnarBook,
    seller_table: &SellerRefTable,
    only_blueprint: Option<u64>,
    mut on_blueprint: F,
) where
    F: FnMut(u64, &[ScannedListing]),
{
    let plans: Vec<ShapePlan> = book
        .shapes
        .iter()
        .map(|s| ShapePlan::compile(s, &book.seller_columns))
        .collect();
    let mut cursors = vec![0usize; book.columns.len()];
    let mut listing_pos = 0usize;
    let mut bp_buf: Vec<ScannedListing> = Vec::new();

    for (key, &run) in book.keys.iter().zip(book.runs.iter()) {
        if run <= 0 {
            continue;
        }
        let run_len = run as usize;
        let bp_id = key.trim().parse::<u64>().unwrap_or(0);
        let interested = only_blueprint.is_none_or(|target| target == bp_id);
        bp_buf.clear();
        if interested && bp_buf.capacity() < run_len {
            bp_buf.reserve(run_len - bp_buf.capacity());
        }

        for _ in 0..run_len {
            let Some(&shape_idx) = book.shape_indices.get(listing_pos) else {
                break;
            };
            listing_pos += 1;
            let Some(plan) = plans.get(shape_idx as usize) else {
                continue;
            };

            if interested && plan.is_object {
                let qty_raw = col_i64(&book.columns, &cursors, plan.quantity).unwrap_or(0);
                let unit_cents = col_i64(&book.columns, &cursors, plan.price_dot_cents)
                    .or_else(|| col_i64(&book.columns, &cursors, plan.price_cents))
                    .unwrap_or(0);
                if qty_raw > 0 && unit_cents > 0 {
                    let currency_raw = col_str(&book.columns, &cursors, plan.price_dot_currency);
                    let currency = if !currency_raw.is_empty() {
                        currency_raw
                    } else {
                        let c2 = col_str(&book.columns, &cursors, plan.price_currency);
                        if c2.is_empty() {
                            "EUR".to_string()
                        } else {
                            c2
                        }
                    };
                    let mut seller_ref = None;
                    let mut inline_meta = None;
                    let seller_id = if let Some(cid) = plan.user_seller_col {
                        if let Some(r) = col_u64(&book.columns, &cursors, Some(cid)) {
                            seller_ref = Some(r);
                            seller_table.get(r).map(|m| m.seller_id)
                        } else {
                            None
                        }
                    } else if let Some(sid) = col_u64(&book.columns, &cursors, plan.user_inline.id)
                    {
                        inline_meta = Some(SellerMeta {
                            seller_id: sid,
                            username: col_str(&book.columns, &cursors, plan.user_inline.username),
                            country_code: col_str(
                                &book.columns,
                                &cursors,
                                plan.user_inline.country_code,
                            ),
                            user_type: col_str(&book.columns, &cursors, plan.user_inline.user_type),
                            can_sell_via_hub: col_bool(
                                &book.columns,
                                &cursors,
                                plan.user_inline.can_sell_via_hub,
                            ),
                            can_sell_sealed_with_ct_zero: col_bool(
                                &book.columns,
                                &cursors,
                                plan.user_inline.can_sell_sealed,
                            ),
                        });
                        Some(sid)
                    } else {
                        None
                    };

                    if let Some(seller_id) = seller_id {
                        let condition = col_str(&book.columns, &cursors, plan.condition);
                        let language =
                            col_str(&book.columns, &cursors, plan.language).to_ascii_lowercase();
                        let foil = col_bool(&book.columns, &cursors, plan.foil);
                        let first_edition = col_bool(&book.columns, &cursors, plan.first_edition);
                        let graded = col_bool(&book.columns, &cursors, plan.graded);
                        let name = col_str(&book.columns, &cursors, plan.name_en);
                        let expansion = col_str(&book.columns, &cursors, plan.expansion_name_en);
                        bp_buf.push(ScannedListing {
                            seller_id,
                            seller_ref,
                            inline_meta,
                            name,
                            expansion,
                            facet: FacetKey {
                                condition,
                                language,
                                foil,
                                first_edition,
                                graded,
                            },
                            quantity: u32::try_from(qty_raw).unwrap_or(u32::MAX),
                            unit_cents,
                            currency,
                        });
                    }
                }
            }

            for &cid in &plan.all_cols {
                cursors[cid] += 1;
            }
        }

        if interested && !bp_buf.is_empty() {
            on_blueprint(bp_id, &bp_buf);
            if only_blueprint.is_some() {
                break;
            }
        }
    }
}

fn compute_facet_floors(listings: &[ScannedListing]) -> HashMap<&FacetKey, FacetFloor> {
    let mut per_facet_seller: HashMap<&FacetKey, HashMap<u64, i64>> = HashMap::new();
    for item in listings {
        if !item.currency.eq_ignore_ascii_case("EUR") {
            continue;
        }
        let sellers_map = per_facet_seller.entry(&item.facet).or_default();
        sellers_map
            .entry(item.seller_id)
            .and_modify(|min_c| {
                if item.unit_cents < *min_c {
                    *min_c = item.unit_cents;
                }
            })
            .or_insert(item.unit_cents);
    }

    let mut out = HashMap::with_capacity(per_facet_seller.len());
    for (facet, sellers_map) in per_facet_seller {
        let mut best: Option<(i64, u64)> = None;
        let mut second: Option<i64> = None;
        for (&sid, &cents) in &sellers_map {
            match best {
                None => best = Some((cents, sid)),
                Some((bc, _)) if cents < bc => {
                    second = Some(bc);
                    best = Some((cents, sid));
                }
                Some(_) => {
                    if second.is_none_or(|sc| cents < sc) {
                        second = Some(cents);
                    }
                }
            }
        }
        if let Some((cheapest_cents, cheapest_seller_id)) = best {
            out.insert(
                facet,
                FacetFloor {
                    cheapest_cents,
                    cheapest_seller_id,
                    second_cents: second,
                    distinct_sellers: sellers_map.len() as u32,
                },
            );
        }
    }
    out
}

pub fn parse_book_filename(name: &str) -> Option<(u16, u32)> {
    let stem = name.strip_suffix(".ctb")?;
    let (g, e) = stem.split_once('-')?;
    Some((g.parse().ok()?, e.parse().ok()?))
}

pub fn discover_books(books_dir: &Path) -> Result<Vec<(u16, u32, PathBuf, String)>, Error> {
    let mut found = Vec::new();
    for entry in
        fs::read_dir(books_dir).map_err(|e| Error::new(format!("{}: {e}", books_dir.display())))?
    {
        let entry = entry.map_err(|e| Error::new(e.to_string()))?;
        let fname = entry.file_name().to_string_lossy().into_owned();
        if let Some((game_id, exp_id)) = parse_book_filename(&fname) {
            found.push((game_id, exp_id, entry.path(), fname));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    Ok(found)
}

#[derive(Default)]
struct PerBookSellerAccum {
    meta: Option<SellerMeta>,
    listing_count: u32,
    total_qty: u64,
    unique_blueprints: u32,
    asking_cents: i64,
    market_floor_cents: i64,
    sole_seller_listings: u32,
    sole_seller_asking_cents: i64,
    top_items: Vec<TopItem>,
}

fn push_top_item(top: &mut Vec<TopItem>, candidate: TopItem, cap: usize) {
    if top.len() < cap {
        top.push(candidate);
        top.sort_by(|a, b| {
            b.line_cents
                .cmp(&a.line_cents)
                .then(a.blueprint_id.cmp(&b.blueprint_id))
        });
        return;
    }
    if let Some(last) = top.last() {
        if candidate.line_cents > last.line_cents {
            top.pop();
            top.push(candidate);
            top.sort_by(|a, b| {
                b.line_cents
                    .cmp(&a.line_cents)
                    .then(a.blueprint_id.cmp(&b.blueprint_id))
            });
        }
    }
}

struct BookScanResult {
    book_idx: u32,
    entry: BookEntry,
    sellers: HashMap<u64, PerBookSellerAccum>,
}

/// Build a `SellerIndexFile` in parallel from all `<game>-<exp>.ctb` files in `books_dir`.
pub fn build_index(books_dir: &Path, jobs: usize) -> Result<SellerIndexFile, Error> {
    let sellers_path = books_dir.join(SELLERS_FILE);
    let seller_table = if sellers_path.exists() {
        let s = Sellers::load(&sellers_path)?;
        SellerRefTable::from_sellers(&s)
    } else {
        SellerRefTable { by_ref: Vec::new() }
    };

    let files = discover_books(books_dir)?;
    let total_books = files.len();
    let work: Vec<(u32, u16, u32, PathBuf, String)> = files
        .into_iter()
        .enumerate()
        .map(|(i, (g, e, p, f))| (i as u32, g, e, p, f))
        .collect();
    let queue = Mutex::new(work.into_iter());
    let results: Mutex<Vec<BookScanResult>> = Mutex::new(Vec::with_capacity(total_books));
    let first_error: Mutex<Option<Error>> = Mutex::new(None);
    let threads = jobs.max(1);

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                if first_error.lock().unwrap().is_some() {
                    return;
                }
                let next = queue.lock().unwrap().next();
                let Some((book_idx, game_id, exp_id, path, fname)) = next else {
                    return;
                };
                match scan_one_book(book_idx, game_id, exp_id, &path, fname, &seller_table) {
                    Ok(res) => results.lock().unwrap().push(res),
                    Err(err) => {
                        let mut slot = first_error.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(err);
                        }
                        return;
                    }
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().unwrap() {
        return Err(err);
    }

    let mut book_results = results.into_inner().unwrap();
    book_results.sort_by_key(|r| r.book_idx);

    let mut books = Vec::with_capacity(book_results.len());
    let mut seller_meta_map: HashMap<u64, SellerMeta> = HashMap::new();
    let mut seller_games: HashMap<(u64, u16), SellerGameStats> = HashMap::new();
    let mut seller_books: HashMap<u64, Vec<u32>> = HashMap::new();

    for res in book_results {
        let game_id = res.entry.game_id;
        let book_idx = res.book_idx;
        books.push(res.entry);

        for (sid, acc) in res.sellers {
            if let Some(meta) = acc.meta {
                seller_meta_map.entry(sid).or_insert(meta);
            }
            seller_books.entry(sid).or_default().push(book_idx);
            let gs = seller_games
                .entry((sid, game_id))
                .or_insert_with(|| SellerGameStats {
                    game_id,
                    listing_count: 0,
                    total_qty: 0,
                    unique_blueprints: 0,
                    asking_cents: 0,
                    market_floor_cents: 0,
                    sole_seller_listings: 0,
                    sole_seller_asking_cents: 0,
                    top_items: Vec::new(),
                });
            gs.listing_count = gs.listing_count.saturating_add(acc.listing_count);
            gs.total_qty = gs.total_qty.saturating_add(acc.total_qty);
            gs.unique_blueprints = gs.unique_blueprints.saturating_add(acc.unique_blueprints);
            gs.asking_cents = gs.asking_cents.saturating_add(acc.asking_cents);
            gs.market_floor_cents = gs.market_floor_cents.saturating_add(acc.market_floor_cents);
            gs.sole_seller_listings = gs
                .sole_seller_listings
                .saturating_add(acc.sole_seller_listings);
            gs.sole_seller_asking_cents = gs
                .sole_seller_asking_cents
                .saturating_add(acc.sole_seller_asking_cents);
            for item in acc.top_items {
                push_top_item(&mut gs.top_items, item, TOP_ITEMS_PER_GAME);
            }
        }
    }

    let mut per_seller_games: HashMap<u64, Vec<SellerGameStats>> = HashMap::new();
    for ((sid, _), gs) in seller_games {
        per_seller_games.entry(sid).or_default().push(gs);
    }

    let mut sellers: Vec<SellerRecord> = Vec::with_capacity(per_seller_games.len());
    for (sid, mut games) in per_seller_games {
        games.sort_by_key(|g| g.game_id);
        let mut book_ids = seller_books.remove(&sid).unwrap_or_default();
        book_ids.sort_unstable();
        book_ids.dedup();
        let meta = seller_meta_map.remove(&sid);
        sellers.push(SellerRecord {
            seller_id: sid,
            username: meta
                .as_ref()
                .map(|m| m.username.clone())
                .unwrap_or_default(),
            country_code: meta
                .as_ref()
                .map(|m| m.country_code.clone())
                .unwrap_or_default(),
            user_type: meta
                .as_ref()
                .map(|m| m.user_type.clone())
                .unwrap_or_default(),
            can_sell_via_hub: meta.as_ref().is_some_and(|m| m.can_sell_via_hub),
            can_sell_sealed_with_ct_zero: meta
                .as_ref()
                .is_some_and(|m| m.can_sell_sealed_with_ct_zero),
            games,
            book_ids,
        });
    }
    sellers.sort_by_key(|s| s.seller_id);

    Ok(SellerIndexFile {
        version: INDEX_VERSION,
        books,
        sellers,
    })
}

fn scan_one_book(
    book_idx: u32,
    game_id: u16,
    exp_id: u32,
    path: &Path,
    fname: String,
    seller_table: &SellerRefTable,
) -> Result<BookScanResult, Error> {
    let bytes = fs::read(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    let book = read_columnar(&bytes)?;
    let entry = BookEntry {
        game_id,
        expansion_id: exp_id,
        file: fname,
        blueprints: u32::try_from(book.header.counts.blueprints).unwrap_or(u32::MAX),
        listings: book.header.counts.listings,
    };

    let mut sellers: HashMap<u64, PerBookSellerAccum> = HashMap::new();
    let mut seen_bp_sellers: HashSet<u64> = HashSet::new();

    scan_blueprint_listings(&book, seller_table, None, |bp_id, listings| {
        let floors = compute_facet_floors(listings);
        seen_bp_sellers.clear();

        for item in listings {
            if !item.currency.eq_ignore_ascii_case("EUR") {
                continue;
            }
            let floor = floors.get(&item.facet);
            let floor_unit = floor.map_or(item.unit_cents, |f| f.cheapest_cents);
            let line_cents = item.unit_cents.saturating_mul(i64::from(item.quantity));
            let floor_line = floor_unit.saturating_mul(i64::from(item.quantity));
            let sole = floor.is_some_and(|f| f.distinct_sellers == 1);

            let acc = sellers.entry(item.seller_id).or_default();
            if acc.meta.is_none() {
                if let Some(r) = item.seller_ref {
                    acc.meta = seller_table.get(r).cloned();
                } else if let Some(ref im) = item.inline_meta {
                    acc.meta = Some(im.clone());
                }
            }
            acc.listing_count = acc.listing_count.saturating_add(1);
            acc.total_qty = acc.total_qty.saturating_add(u64::from(item.quantity));
            if seen_bp_sellers.insert(item.seller_id) {
                acc.unique_blueprints = acc.unique_blueprints.saturating_add(1);
            }
            acc.asking_cents = acc.asking_cents.saturating_add(line_cents);
            acc.market_floor_cents = acc.market_floor_cents.saturating_add(floor_line);
            if sole {
                acc.sole_seller_listings = acc.sole_seller_listings.saturating_add(1);
                acc.sole_seller_asking_cents =
                    acc.sole_seller_asking_cents.saturating_add(line_cents);
            }
            push_top_item(
                &mut acc.top_items,
                TopItem {
                    blueprint_id: bp_id,
                    name: item.name.clone(),
                    expansion: item.expansion.clone(),
                    condition: item.facet.condition.clone(),
                    language: item.facet.language.clone(),
                    quantity: item.quantity,
                    unit_cents: item.unit_cents,
                    line_cents,
                    floor_unit_cents: floor_unit,
                },
                TOP_ITEMS_PER_GAME,
            );
        }
    });

    Ok(BookScanResult {
        book_idx,
        entry,
        sellers,
    })
}

/// Encode a `SellerIndexFile` into the `CTIX` binary format.
pub fn encode_index(index: &SellerIndexFile, quality: u32) -> Result<Vec<u8>, Error> {
    let json = serde_json::to_vec(index).map_err(|e| Error::new(e.to_string()))?;
    let payload = brotli_compress(&json, quality)?;
    let mut out = Vec::with_capacity(INDEX_HEADER_LEN + payload.len());
    out.extend_from_slice(INDEX_MAGIC);
    out.extend_from_slice(&index.version.to_le_bytes());
    out.extend_from_slice(&(index.sellers.len() as u32).to_le_bytes());
    out.extend_from_slice(&(index.books.len() as u32).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a `CTIX` binary index file.
pub fn decode_index(bytes: &[u8]) -> Result<SellerIndexFile, Error> {
    if bytes.len() < INDEX_HEADER_LEN {
        return Err(Error::new("ctix file shorter than header"));
    }
    if &bytes[0..4] != INDEX_MAGIC {
        return Err(Error::new("bad ctix magic"));
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != INDEX_VERSION {
        return Err(Error::new(format!("unsupported ctix version {version}")));
    }
    let payload_len = u64::from_le_bytes(bytes[16..24].try_into().unwrap());
    if bytes.len() as u64 != INDEX_HEADER_LEN as u64 + payload_len {
        return Err(Error::new(format!(
            "ctix length mismatch: file {} bytes, header expects {}",
            bytes.len(),
            INDEX_HEADER_LEN as u64 + payload_len
        )));
    }
    let mut raw = Vec::with_capacity((payload_len as usize).saturating_mul(6));
    brotli::BrotliDecompress(&mut &bytes[INDEX_HEADER_LEN..], &mut raw)
        .map_err(|e| Error::new(format!("ctix brotli: {e}")))?;
    serde_json::from_slice(&raw).map_err(|e| Error::new(format!("ctix json: {e}")))
}

pub fn write_index_file(
    path: &Path,
    index: &SellerIndexFile,
    quality: u32,
) -> Result<usize, Error> {
    let encoded = encode_index(index, quality)?;
    let len = encoded.len();
    write_atomic(path, &encoded).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    Ok(len)
}

pub fn load_index_file(path: &Path) -> Result<SellerIndexFile, Error> {
    let bytes = fs::read(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    decode_index(&bytes)
}

/// Find a seller in an index by numeric `seller_id` or case-insensitive exact `username`.
pub fn find_seller<'a>(index: &'a SellerIndexFile, query: &str) -> Option<&'a SellerRecord> {
    let q = query.trim();
    if let Ok(id) = q.parse::<u64>() {
        if let Ok(pos) = index.sellers.binary_search_by_key(&id, |s| s.seller_id) {
            return Some(&index.sellers[pos]);
        }
    }
    index
        .sellers
        .iter()
        .find(|s| s.username.eq_ignore_ascii_case(q))
}

/// Full line-item lookup for one seller, using the inverted `book_ids` index when available
/// to skip all `.ctb` books where the seller does not appear.
pub fn query_seller_items(
    books_dir: &Path,
    index: Option<&SellerIndexFile>,
    query: &str,
    game_filter: Option<u16>,
    jobs: usize,
) -> Result<SellerItemsReport, Error> {
    let sellers_path = books_dir.join(SELLERS_FILE);
    let seller_table = if sellers_path.exists() {
        let s = Sellers::load(&sellers_path)?;
        SellerRefTable::from_sellers(&s)
    } else {
        SellerRefTable { by_ref: Vec::new() }
    };

    let (target_meta, target_books, total_books): (SellerMeta, Vec<(u16, u32, PathBuf)>, usize) =
        if let Some(idx) = index {
            let rec = find_seller(idx, query)
                .ok_or_else(|| Error::new(format!("seller '{query}' not found in index")))?;
            let meta = SellerMeta {
                seller_id: rec.seller_id,
                username: rec.username.clone(),
                country_code: rec.country_code.clone(),
                user_type: rec.user_type.clone(),
                can_sell_via_hub: rec.can_sell_via_hub,
                can_sell_sealed_with_ct_zero: rec.can_sell_sealed_with_ct_zero,
            };
            let books: Vec<(u16, u32, PathBuf)> = rec
                .book_ids
                .iter()
                .filter_map(|&bi| idx.books.get(bi as usize))
                .filter(|b| game_filter.is_none_or(|gid| b.game_id == gid))
                .map(|b| (b.game_id, b.expansion_id, books_dir.join(&b.file)))
                .collect();
            (meta, books, idx.books.len())
        } else {
            let q = query.trim();
            let parsed_id = q.parse::<u64>().ok();
            let meta = seller_table
                .by_ref
                .iter()
                .flatten()
                .find(|m| {
                    parsed_id.is_some_and(|id| m.seller_id == id)
                        || m.username.eq_ignore_ascii_case(q)
                })
                .cloned()
                .ok_or_else(|| {
                    Error::new(format!("seller '{query}' not found in sellers.jsonl"))
                })?;
            let all = discover_books(books_dir)?;
            let total = all.len();
            let books: Vec<(u16, u32, PathBuf)> = all
                .into_iter()
                .filter(|(g, _, _, _)| game_filter.is_none_or(|gid| *g == gid))
                .map(|(g, e, p, _)| (g, e, p))
                .collect();
            (meta, books, total)
        };

    let books_scanned = target_books.len();
    let target_sid = target_meta.seller_id;
    let queue = Mutex::new(target_books.into_iter());
    let collected: Mutex<Vec<SellerItemDetail>> = Mutex::new(Vec::new());
    let first_error: Mutex<Option<Error>> = Mutex::new(None);
    let threads = jobs.max(1).min(books_scanned.max(1));

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                if first_error.lock().unwrap().is_some() {
                    return;
                }
                let next = queue.lock().unwrap().next();
                let Some((game_id, exp_id, path)) = next else {
                    return;
                };
                let bytes = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        let mut slot = first_error.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(Error::new(format!("{}: {e}", path.display())));
                        }
                        return;
                    }
                };
                let book = match read_columnar(&bytes) {
                    Ok(b) => b,
                    Err(e) => {
                        let mut slot = first_error.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                        return;
                    }
                };
                let mut local = Vec::new();
                scan_blueprint_listings(&book, &seller_table, None, |bp_id, listings| {
                    if !listings.iter().any(|l| l.seller_id == target_sid) {
                        return;
                    }
                    let floors = compute_facet_floors(listings);
                    for item in listings {
                        if item.seller_id != target_sid
                            || !item.currency.eq_ignore_ascii_case("EUR")
                        {
                            continue;
                        }
                        let floor = floors.get(&item.facet);
                        let floor_unit = floor.map_or(item.unit_cents, |f| f.cheapest_cents);
                        let other_floor = floor.and_then(|f| {
                            if f.cheapest_seller_id == target_sid {
                                f.second_cents
                            } else {
                                Some(f.cheapest_cents)
                            }
                        });
                        let sole = floor.is_some_and(|f| f.distinct_sellers == 1);
                        let qty_i64 = i64::from(item.quantity);
                        local.push(SellerItemDetail {
                            game_id,
                            expansion_id: exp_id,
                            blueprint_id: bp_id,
                            name: item.name.clone(),
                            expansion: item.expansion.clone(),
                            condition: item.facet.condition.clone(),
                            language: item.facet.language.clone(),
                            foil: item.facet.foil,
                            first_edition: item.facet.first_edition,
                            graded: item.facet.graded,
                            quantity: item.quantity,
                            unit_cents: item.unit_cents,
                            line_cents: item.unit_cents.saturating_mul(qty_i64),
                            floor_unit_cents: floor_unit,
                            floor_line_cents: floor_unit.saturating_mul(qty_i64),
                            other_floor_unit_cents: other_floor,
                            sole_seller: sole,
                        });
                    }
                });
                if !local.is_empty() {
                    collected.lock().unwrap().extend(local);
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().unwrap() {
        return Err(err);
    }

    let mut items = collected.into_inner().unwrap();
    items.sort_by(|a, b| {
        b.line_cents
            .cmp(&a.line_cents)
            .then(a.blueprint_id.cmp(&b.blueprint_id))
    });

    let mut unique_bps: HashSet<(u16, u64)> = HashSet::new();
    let mut by_game_map: BTreeMap<String, BucketSummary> = BTreeMap::new();
    let mut by_cond_map: BTreeMap<String, BucketSummary> = BTreeMap::new();
    let mut by_lang_map: BTreeMap<String, BucketSummary> = BTreeMap::new();
    let mut by_tier_map: BTreeMap<String, BucketSummary> = BTreeMap::new();

    let mut total_qty = 0u64;
    let mut asking_cents = 0i64;
    let mut market_floor_cents = 0i64;
    let mut market_capped_cents = 0i64;
    let mut sole_seller_listings = 0u32;
    let mut sole_seller_asking_cents = 0i64;

    for it in &items {
        unique_bps.insert((it.game_id, it.blueprint_id));
        total_qty = total_qty.saturating_add(u64::from(it.quantity));
        asking_cents = asking_cents.saturating_add(it.line_cents);
        market_floor_cents = market_floor_cents.saturating_add(it.floor_line_cents);
        let capped_unit = it
            .other_floor_unit_cents
            .map_or(it.unit_cents, |o| o.min(it.unit_cents));
        market_capped_cents =
            market_capped_cents.saturating_add(capped_unit.saturating_mul(i64::from(it.quantity)));
        if it.sole_seller {
            sole_seller_listings += 1;
            sole_seller_asking_cents = sole_seller_asking_cents.saturating_add(it.line_cents);
        }

        let add_bucket = |map: &mut BTreeMap<String, BucketSummary>, key: String| {
            let b = map.entry(key.clone()).or_insert_with(|| BucketSummary {
                key,
                listings: 0,
                total_qty: 0,
                asking_cents: 0,
                market_floor_cents: 0,
            });
            b.listings += 1;
            b.total_qty += u64::from(it.quantity);
            b.asking_cents += it.line_cents;
            b.market_floor_cents += it.floor_line_cents;
        };
        add_bucket(&mut by_game_map, format!("game-{}", it.game_id));
        add_bucket(
            &mut by_cond_map,
            if it.condition.is_empty() {
                "Unknown".into()
            } else {
                it.condition.clone()
            },
        );
        add_bucket(
            &mut by_lang_map,
            if it.language.is_empty() {
                "unknown".into()
            } else {
                it.language.clone()
            },
        );
        let tier = if it.unit_cents >= 50_000 {
            ">= €500"
        } else if it.unit_cents >= 10_000 {
            "€100–499"
        } else if it.unit_cents >= 2_000 {
            "€20–99"
        } else if it.unit_cents >= 500 {
            "€5–19"
        } else {
            "< €5"
        };
        add_bucket(&mut by_tier_map, tier.to_string());
    }

    let sort_buckets = |m: BTreeMap<String, BucketSummary>| -> Vec<BucketSummary> {
        let mut v: Vec<_> = m.into_values().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.asking_cents));
        v
    };

    Ok(SellerItemsReport {
        seller_id: target_meta.seller_id,
        username: target_meta.username,
        country_code: target_meta.country_code,
        user_type: target_meta.user_type,
        can_sell_via_hub: target_meta.can_sell_via_hub,
        can_sell_sealed_with_ct_zero: target_meta.can_sell_sealed_with_ct_zero,
        books_scanned,
        total_books_in_archive: total_books,
        listing_count: items.len() as u32,
        total_qty,
        unique_blueprints: unique_bps.len() as u32,
        asking_cents,
        market_floor_cents,
        market_capped_cents,
        sole_seller_listings,
        sole_seller_asking_cents,
        by_game: sort_buckets(by_game_map),
        by_condition: sort_buckets(by_cond_map),
        by_language: sort_buckets(by_lang_map),
        by_tier: sort_buckets(by_tier_map),
        items,
    })
}

/// Find every active listing for one blueprint across `.ctb` books in `books_dir`.
pub fn query_blueprint(
    books_dir: &Path,
    blueprint_id: u64,
    game_filter: Option<u16>,
    jobs: usize,
) -> Result<Vec<BlueprintListing>, Error> {
    let sellers_path = books_dir.join(SELLERS_FILE);
    let seller_table = if sellers_path.exists() {
        let s = Sellers::load(&sellers_path)?;
        SellerRefTable::from_sellers(&s)
    } else {
        SellerRefTable { by_ref: Vec::new() }
    };
    let all = discover_books(books_dir)?;
    let target: Vec<(u16, u32, PathBuf)> = all
        .into_iter()
        .filter(|(g, _, _, _)| game_filter.is_none_or(|gid| *g == gid))
        .map(|(g, e, p, _)| (g, e, p))
        .collect();
    let queue = Mutex::new(target.into_iter());
    let found: Mutex<Vec<BlueprintListing>> = Mutex::new(Vec::new());
    let threads = jobs.max(1);

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let next = queue.lock().unwrap().next();
                let Some((game_id, exp_id, path)) = next else {
                    return;
                };
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let Ok(book) = read_columnar(&bytes) else {
                    continue;
                };
                let mut local = Vec::new();
                scan_blueprint_listings(
                    &book,
                    &seller_table,
                    Some(blueprint_id),
                    |bp_id, listings| {
                        for item in listings {
                            let meta = item
                                .seller_ref
                                .and_then(|r| seller_table.get(r))
                                .or(item.inline_meta.as_ref());
                            local.push(BlueprintListing {
                                game_id,
                                expansion_id: exp_id,
                                blueprint_id: bp_id,
                                seller_id: item.seller_id,
                                username: meta.map(|m| m.username.clone()).unwrap_or_default(),
                                country_code: meta
                                    .map(|m| m.country_code.clone())
                                    .unwrap_or_default(),
                                can_sell_via_hub: meta.is_some_and(|m| m.can_sell_via_hub),
                                name: item.name.clone(),
                                expansion: item.expansion.clone(),
                                condition: item.facet.condition.clone(),
                                language: item.facet.language.clone(),
                                foil: item.facet.foil,
                                first_edition: item.facet.first_edition,
                                graded: item.facet.graded,
                                quantity: item.quantity,
                                unit_cents: item.unit_cents,
                                currency: item.currency.clone(),
                            });
                        }
                    },
                );
                if !local.is_empty() {
                    found.lock().unwrap().extend(local);
                }
            });
        }
    });

    let mut out = found.into_inner().unwrap();
    out.sort_by_key(|l| l.unit_cents);
    Ok(out)
}

fn escape_pg_copy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// Emit PostgreSQL `COPY ... FROM STDIN` TSV rows for `cardtrader_seller_stock_daily`.
pub fn write_pg_copy_tsv<W: Write>(
    index: &SellerIndexFile,
    snapshot_date: &str,
    out: &mut W,
) -> std::io::Result<usize> {
    let mut rows = 0usize;
    for seller in &index.sellers {
        let uname = escape_pg_copy(&seller.username);
        let country = escape_pg_copy(&seller.country_code);
        let utype = escape_pg_copy(&seller.user_type);
        let hub = if seller.can_sell_via_hub { "t" } else { "f" };
        let sealed = if seller.can_sell_sealed_with_ct_zero {
            "t"
        } else {
            "f"
        };
        for g in &seller.games {
            let top_json = serde_json::to_string(&g.top_items).unwrap_or_else(|_| "[]".into());
            let top_esc = escape_pg_copy(&top_json);
            writeln!(
                out,
                "{snapshot_date}\t{}\t{uname}\t{country}\t{utype}\t{hub}\t{sealed}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{top_esc}",
                seller.seller_id,
                g.game_id,
                g.listing_count,
                g.total_qty,
                g.unique_blueprints,
                g.asking_cents,
                g.market_floor_cents,
                g.sole_seller_listings,
                g.sole_seller_asking_cents,
            )?;
            rows += 1;
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_with_sellers;
    use serde_json::json;
    use std::sync::RwLock;

    #[test]
    fn round_trip_index_and_exact_facet_floor() {
        let dir =
            std::env::temp_dir().join(format!("ctbook-seller-index-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let sellers = RwLock::new(Sellers::open(&dir.join(SELLERS_FILE)).unwrap());
        let book1 = json!({
            "1001": [
                {
                    "id": 1,
                    "blueprint_id": 1001,
                    "name_en": "Treecko Gold Star",
                    "expansion": {"id": 10, "name_en": "EX Team Rocket Returns"},
                    "quantity": 1,
                    "graded": false,
                    "properties_hash": {
                        "condition": "Poor",
                        "pokemon_language": "en",
                        "pokemon_reverse": false,
                        "first_edition": false
                    },
                    "user": {"id": 200065, "username": "Pandaroni", "country_code": "IT", "user_type": "normal", "can_sell_via_hub": true, "can_sell_sealed_with_ct_zero": true},
                    "price": {"cents": 600000, "currency": "EUR"}
                },
                {
                    "id": 2,
                    "blueprint_id": 1001,
                    "name_en": "Treecko Gold Star",
                    "expansion": {"id": 10, "name_en": "EX Team Rocket Returns"},
                    "quantity": 1,
                    "graded": false,
                    "properties_hash": {
                        "condition": "Poor",
                        "pokemon_language": "en",
                        "pokemon_reverse": false,
                        "first_edition": false
                    },
                    "user": {"id": 999, "username": "CheaperShop", "country_code": "DE", "user_type": "pro", "can_sell_via_hub": true, "can_sell_sealed_with_ct_zero": false},
                    "price": {"cents": 450000, "currency": "EUR"}
                }
            ],
            "1002": [
                {
                    "id": 3,
                    "blueprint_id": 1002,
                    "name_en": "Sole Rare Card",
                    "expansion": {"id": 10, "name_en": "EX Team Rocket Returns"},
                    "quantity": 2,
                    "graded": false,
                    "properties_hash": {
                        "condition": "Near Mint",
                        "pokemon_language": "it",
                        "pokemon_reverse": false,
                        "first_edition": false
                    },
                    "user": {"id": 200065, "username": "Pandaroni", "country_code": "IT", "user_type": "normal", "can_sell_via_hub": true, "can_sell_sealed_with_ct_zero": true},
                    "price": {"cents": 10000, "currency": "EUR"}
                }
            ]
        });
        let book2 = json!({
            "2001": [
                {
                    "id": 4,
                    "blueprint_id": 2001,
                    "name_en": "Other Seller Only",
                    "expansion": {"id": 20, "name_en": "Other Set"},
                    "quantity": 3,
                    "graded": false,
                    "properties_hash": {"condition": "Near Mint", "mtg_language": "en", "mtg_foil": false},
                    "user": {"id": 999, "username": "CheaperShop", "country_code": "DE", "user_type": "pro", "can_sell_via_hub": true, "can_sell_sealed_with_ct_zero": false},
                    "price": {"cents": 500, "currency": "EUR"}
                }
            ]
        });

        let ctb1 = write_with_sellers(&book1, 4, &sellers).unwrap();
        let ctb2 = write_with_sellers(&book2, 4, &sellers).unwrap();
        write_atomic(&dir.join("5-10.ctb"), &ctb1).unwrap();
        write_atomic(&dir.join("1-20.ctb"), &ctb2).unwrap();

        let index = build_index(&dir, 2).unwrap();
        let ix_path = dir.join(SELLER_INDEX_FILE);
        write_index_file(&ix_path, &index, 6).unwrap();
        let loaded = load_index_file(&ix_path).unwrap();
        assert_eq!(index, loaded);

        // Pandaroni should only point to 1 of the 2 books (5-10.ctb).
        let pandaroni = find_seller(&loaded, "pandaroni").unwrap();
        assert_eq!(pandaroni.seller_id, 200065);
        assert_eq!(pandaroni.book_ids.len(), 1);
        assert_eq!(pandaroni.total_asking_cents(None), 620000);
        // Floor: 450000 (from CheaperShop) + 2*10000 (sole seller) = 470000
        assert_eq!(pandaroni.total_floor_cents(None), 470000);
        assert_eq!(pandaroni.games[0].sole_seller_listings, 1);

        // Inverted-index line-item lookup skips 1-20.ctb!
        let report = query_seller_items(&dir, Some(&loaded), "200065", None, 2).unwrap();
        assert_eq!(report.books_scanned, 1);
        assert_eq!(report.total_books_in_archive, 2);
        assert_eq!(report.asking_cents, 620000);
        assert_eq!(report.market_floor_cents, 470000);
        assert_eq!(report.items.len(), 2);

        // PG COPY TSV output
        let mut tsv = Vec::new();
        let n = write_pg_copy_tsv(&loaded, "2026-12-29", &mut tsv).unwrap();
        assert_eq!(n, 3);
        let text = String::from_utf8(tsv).unwrap();
        assert!(text.contains("2026-12-29\t200065\tPandaroni\tIT"));

        // Blueprint lookup
        let bp_listings = query_blueprint(&dir, 1001, Some(5), 2).unwrap();
        assert_eq!(bp_listings.len(), 2);
        assert_eq!(bp_listings[0].unit_cents, 450000);
        assert_eq!(bp_listings[1].unit_cents, 600000);

        let _ = fs::remove_dir_all(&dir);
    }
}
