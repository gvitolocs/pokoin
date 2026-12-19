//! Zero-map columnar scanner for `.ctb` listing books.
//!
//! Reads only the fields needed for CardTrader Zero / 1-day-ready eligibility
//! directly from [`ctbook::ColumnarBook`] columns and a pre-parsed
//! [`SellerIndex`], avoiding 26M+ per-listing `serde_json::Map` allocations,
//! `user` clones, and per-listing regex evaluations while staying bit-for-bit
//! identical to [`crate::eligibility::eligible_cardtrader`].

use std::collections::{HashMap, HashSet};

use ctbook::{ColumnData, ColumnarBook, Sellers};
use serde_json::Value;

use crate::eligibility::{flag_is_true, is_one_day_ready, is_placeholder_eur};
use crate::money::{parse_rat, price_to_pkn, Rat};
use crate::rank::{Offer, Provider, Tally};

/// Pre-parsed eligibility summary for one entry in `sellers.jsonl`.
#[derive(Clone, Debug)]
pub struct SellerMeta {
    pub ready_match: bool,
    pub can_sell_via_hub: Option<bool>,
    pub can_sell_sealed: Option<bool>,
    pub country: String,
}

/// Pre-parsed `sellers.jsonl`, indexed by seller reference id.
pub struct SellerIndex {
    entries: Vec<Option<SellerMeta>>,
}

impl SellerIndex {
    pub fn from_sellers(sellers: &Sellers) -> Self {
        let mut entries = Vec::with_capacity(sellers.len());
        for id in 0..sellers.len() {
            let meta = sellers
                .get(id as u64)
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                .and_then(|val| parse_seller_object(&val));
            entries.push(meta);
        }
        Self { entries }
    }

    #[inline]
    pub fn get(&self, reference: u64) -> Option<&SellerMeta> {
        self.entries
            .get(reference as usize)
            .and_then(Option::as_ref)
    }
}

fn parse_seller_object(val: &Value) -> Option<SellerMeta> {
    let map = val.as_object()?;
    let mut ready_match = false;
    let mut joined = String::new();
    for key in ["username", "name", "display_name", "public_name"] {
        if let Some(v) = map.get(key) {
            let s = loose_str_cow(v);
            if !s.is_empty() {
                if !joined.is_empty() {
                    joined.push(' ');
                }
                joined.push_str(&s);
            }
        }
    }
    if !joined.is_empty() && is_one_day_ready(&joined) {
        ready_match = true;
    }
    let can_sell_via_hub = map
        .get("can_sell_via_hub")
        .filter(|v| !v.is_null())
        .map(flag_is_true);
    let can_sell_sealed = map
        .get("can_sell_sealed_with_ct_zero")
        .filter(|v| !v.is_null())
        .map(flag_is_true);
    let raw_country = map
        .get("country_code")
        .filter(|v| !v.is_null())
        .or_else(|| map.get("country").filter(|v| !v.is_null()));
    let country = raw_country
        .map(|v| truncate_chars(loose_str_cow(v).trim(), 40))
        .unwrap_or_default();
    Some(SellerMeta {
        ready_match,
        can_sell_via_hub,
        can_sell_sealed,
        country,
    })
}

#[derive(Default)]
struct InlineUserCols {
    ready_cols: [Option<usize>; 4], // username, name, display_name, public_name
    can_sell_via_hub: Option<usize>,
    can_sell_sealed: Option<usize>,
    country_code: Option<usize>,
    country: Option<usize>,
    present: bool,
}

#[derive(Default)]
struct ShapePlan {
    all_cols: Vec<usize>,
    is_object: bool,
    user_seller_col: Option<usize>,
    user_inline: InlineUserCols,
    seller_inline: InlineUserCols,
    prod_can_sell_via_hub: Option<usize>,
    prod_can_sell_sealed: Option<usize>,
    prod_seller_country: Option<usize>,
    prod_ready_cols: [Option<usize>; 5], // seller_name, seller_display_name, name, name_en, description
    quantity: Option<usize>,
    qty: Option<usize>,
    price_currency: Option<usize>,
    currency: Option<usize>,
    price_dot_currency: Option<usize>,
    price_col: Option<usize>,
    price_amount: Option<usize>,
    price_cents: Option<usize>,
    price_dot_cents: Option<usize>,
    id: Option<usize>,
    product_id: Option<usize>,
    product_id_camel: Option<usize>,
    listing_id: Option<usize>,
    listing_id_camel: Option<usize>,
    blueprint_id: Option<usize>,
    blueprint_id_camel: Option<usize>,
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

fn compile_inline_user(val: Option<&Value>) -> InlineUserCols {
    let mut out = InlineUserCols::default();
    let Some(Value::Object(map)) = val else {
        return out;
    };
    out.present = true;
    out.ready_cols = [
        col_of(map, "username"),
        col_of(map, "name"),
        col_of(map, "display_name"),
        col_of(map, "public_name"),
    ];
    out.can_sell_via_hub = col_of(map, "can_sell_via_hub");
    out.can_sell_sealed = col_of(map, "can_sell_sealed_with_ct_zero");
    out.country_code = col_of(map, "country_code");
    out.country = col_of(map, "country");
    out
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
            } else if u.is_object() {
                plan.user_inline = compile_inline_user(Some(u));
            }
        }
        if let Some(s) = map.get("seller") {
            if s.is_object() {
                plan.seller_inline = compile_inline_user(Some(s));
            }
        }

        plan.prod_can_sell_via_hub = col_of(map, "can_sell_via_hub");
        plan.prod_can_sell_sealed = col_of(map, "can_sell_sealed_with_ct_zero");
        plan.prod_seller_country = col_of(map, "seller_country");
        plan.prod_ready_cols = [
            col_of(map, "seller_name"),
            col_of(map, "seller_display_name"),
            col_of(map, "name"),
            col_of(map, "name_en"),
            col_of(map, "description"),
        ];
        plan.quantity = col_of(map, "quantity");
        plan.qty = col_of(map, "qty");
        plan.price_currency = col_of(map, "price_currency");
        plan.currency = col_of(map, "currency");
        if let Some(price_val) = map.get("price") {
            if let Some(cid) = price_val.as_u64().map(|n| n as usize) {
                plan.price_col = Some(cid);
            } else if let Some(pmap) = price_val.as_object() {
                plan.price_dot_cents = col_of(pmap, "cents");
                plan.price_dot_currency = col_of(pmap, "currency");
            }
        }
        plan.price_amount = col_of(map, "price_amount");
        plan.price_cents = col_of(map, "price_cents");
        plan.id = col_of(map, "id");
        plan.product_id = col_of(map, "product_id");
        plan.product_id_camel = col_of(map, "productId");
        plan.listing_id = col_of(map, "listing_id");
        plan.listing_id_camel = col_of(map, "listingId");
        plan.blueprint_id = col_of(map, "blueprint_id");
        plan.blueprint_id_camel = col_of(map, "blueprintId");
        plan
    }
}

/// Precomputed per-dictionary-entry flags for `Dict` columns so hot loops never
/// re-run regexes or string uppercasing across millions of rows.
struct ColHints {
    dict_ready: Option<Vec<bool>>,
    dict_eur: Option<Vec<Option<bool>>>, // None = null/empty, Some(true) = EUR, Some(false) = other
    dict_flag: Option<Vec<Option<bool>>>,
}

fn build_hints(book: &ColumnarBook, plans: &[ShapePlan]) -> Vec<ColHints> {
    let n = book.columns.len();
    let mut ready_needed = vec![false; n];
    let mut cur_needed = vec![false; n];
    let mut flag_needed = vec![false; n];
    for p in plans {
        for c in p.prod_ready_cols.into_iter().flatten() {
            if c < n {
                ready_needed[c] = true;
            }
        }
        for c in p.user_inline.ready_cols.into_iter().flatten() {
            if c < n {
                ready_needed[c] = true;
            }
        }
        for c in p.seller_inline.ready_cols.into_iter().flatten() {
            if c < n {
                ready_needed[c] = true;
            }
        }
        for c in [p.price_currency, p.currency, p.price_dot_currency]
            .into_iter()
            .flatten()
        {
            if c < n {
                cur_needed[c] = true;
            }
        }
        for c in [
            p.prod_can_sell_via_hub,
            p.prod_can_sell_sealed,
            p.user_inline.can_sell_via_hub,
            p.user_inline.can_sell_sealed,
        ]
        .into_iter()
        .flatten()
        {
            if c < n {
                flag_needed[c] = true;
            }
        }
    }

    book.columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let dict_ready = if ready_needed[i] {
                if let ColumnData::Dict { table, .. } = col {
                    Some(
                        table
                            .iter()
                            .map(|v| {
                                let s = loose_str_cow(v);
                                !s.is_empty() && is_one_day_ready(&s)
                            })
                            .collect(),
                    )
                } else {
                    None
                }
            } else {
                None
            };
            let dict_eur = if cur_needed[i] {
                if let ColumnData::Dict { table, .. } = col {
                    Some(
                        table
                            .iter()
                            .map(|v| {
                                if v.is_null() {
                                    None
                                } else {
                                    let s = loose_str_cow(v);
                                    let trimmed = s.trim();
                                    if trimmed.is_empty() {
                                        None
                                    } else {
                                        Some(trimmed.eq_ignore_ascii_case("EUR"))
                                    }
                                }
                            })
                            .collect(),
                    )
                } else {
                    None
                }
            } else {
                None
            };
            let dict_flag = if flag_needed[i] {
                if let ColumnData::Dict { table, .. } = col {
                    Some(
                        table
                            .iter()
                            .map(|v| (!v.is_null()).then(|| flag_is_true(v)))
                            .collect(),
                    )
                } else {
                    None
                }
            } else {
                None
            };
            ColHints {
                dict_ready,
                dict_eur,
                dict_flag,
            }
        })
        .collect()
}

/// Absorb every eligible CardTrader offer in `book` into `tallies` directly from
/// its columns without building per-listing `serde_json::Map` objects.
pub fn absorb_columnar(
    book: &ColumnarBook,
    sellers: Option<&SellerIndex>,
    rate: Rat,
    tallies: &mut HashMap<i64, Tally>,
) -> Result<(), String> {
    if book.header.needs_sellers && sellers.is_none() {
        return Err(format!("book needs {}", ctbook::SELLERS_FILE));
    }
    let plans: Vec<ShapePlan> = book
        .shapes
        .iter()
        .map(|s| ShapePlan::compile(s, &book.seller_columns))
        .collect();
    let hints = build_hints(book, &plans);
    let mut col_pos = vec![0usize; book.columns.len()];
    let mut shape_pos = 0usize;

    for (key, &run) in book.keys.iter().zip(book.runs.iter()) {
        if run < 0 {
            continue;
        }
        let key_bp = key.trim().parse::<i64>().ok().filter(|&id| id > 0);
        for _ in 0..run {
            let shape_idx = *book
                .shape_indices
                .get(shape_pos)
                .ok_or_else(|| "shape column exhausted".to_string())?
                as usize;
            shape_pos += 1;
            let plan = plans
                .get(shape_idx)
                .ok_or_else(|| "shape index out of range".to_string())?;

            if plan.is_object {
                process_row(book, plan, &hints, &col_pos, sellers, key_bp, rate, tallies);
            }
            for &c in &plan.all_cols {
                col_pos[c] += 1;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn process_row(
    book: &ColumnarBook,
    plan: &ShapePlan,
    hints: &[ColHints],
    pos: &[usize],
    sellers: Option<&SellerIndex>,
    key_bp: Option<i64>,
    rate: Rat,
    tallies: &mut HashMap<i64, Tally>,
) {
    // 1. Resolve seller meta (CTB2 seller reference, zero alloc).
    let seller_meta: Option<&SellerMeta> = plan.user_seller_col.and_then(|c| {
        let idx = pos[c];
        let reference = book.columns[c].get_u64(idx)?;
        sellers?.get(reference)
    });

    // 2. Shipping mode: one_day_ready first, else zero (can_sell_via_hub / can_sell_sealed).
    let shipping_mode = match eval_shipping_mode(book, plan, hints, pos, seller_meta) {
        Some(m) => m,
        None => return,
    };

    // 3. Quantity > 0.
    let quantity = eval_quantity(book, plan, pos);
    if quantity <= 0 {
        return;
    }

    // 4. Currency == EUR.
    if !is_eur_currency(book, plan, hints, pos) {
        return;
    }

    // 5. EUR price > 0 and not placeholder.
    let price_eur = match eval_eur_price(book, plan, pos) {
        Some(p) if p.is_positive() && !is_placeholder_eur(p) => p,
        _ => return,
    };

    // 6. Listing id must be non-empty.
    if !has_nonempty_id(book, plan, pos) {
        return;
    }

    // 7. Blueprint id > 0.
    let blueprint_id = match eval_blueprint_id(book, plan, pos, key_bp) {
        Some(id) => id,
        None => return,
    };

    // 8. Price in PKN.
    let price_pkn = match price_to_pkn(price_eur, rate) {
        Some(p) => p,
        None => return,
    };

    // 9. Fast path: if this blueprint already has a strictly cheaper winner,
    // just bump counts without allocating listing_id/product_id/country Strings.
    if let Some(tally) = tallies.get_mut(&blueprint_id) {
        if price_pkn > tally.winner_price_pkn()
            || (price_pkn == tally.winner_price_pkn()
                && tally.winner_provider() == Provider::Native)
        {
            tally.push_ct_non_winner(quantity);
            return;
        }
    }

    let listing_id = eval_first_text(
        book,
        pos,
        &[
            plan.id,
            plan.product_id,
            plan.product_id_camel,
            plan.listing_id,
            plan.listing_id_camel,
        ],
        160,
    );
    if listing_id.is_empty() {
        return;
    }
    let product_id = {
        let text = eval_first_text(
            book,
            pos,
            &[plan.product_id, plan.product_id_camel, plan.id],
            160,
        );
        if text.is_empty() {
            listing_id.clone()
        } else {
            text
        }
    };
    let country = eval_country(book, plan, pos, seller_meta);

    let offer = Offer {
        blueprint_id,
        provider: Provider::CardTrader,
        price_pkn,
        price_eur: Some(price_eur),
        listing_id,
        product_id,
        quantity,
        country,
        shipping_mode,
        source_snapshot_at: None,
    };
    match tallies.entry(blueprint_id) {
        std::collections::hash_map::Entry::Vacant(slot) => {
            slot.insert(Tally::from_first(offer));
        }
        std::collections::hash_map::Entry::Occupied(mut slot) => slot.get_mut().push(offer),
    }
}

#[inline]
fn col_ready_match(book: &ColumnarBook, hints: &[ColHints], pos: &[usize], col: usize) -> bool {
    let idx = pos[col];
    if let Some(ref table_flags) = hints[col].dict_ready {
        if let ColumnData::Dict { codes, .. } = &book.columns[col] {
            return codes
                .get(idx)
                .and_then(|&c| table_flags.get(c as usize))
                .copied()
                .unwrap_or(false);
        }
    }
    match book.columns[col].get_value(idx) {
        Some(v) => {
            let s = loose_str_cow(v);
            !s.is_empty() && is_one_day_ready(&s)
        }
        None => false,
    }
}

#[inline]
fn col_flag(book: &ColumnarBook, hints: &[ColHints], pos: &[usize], col: usize) -> Option<bool> {
    let idx = pos[col];
    if let Some(ref table_flags) = hints[col].dict_flag {
        if let ColumnData::Dict { codes, .. } = &book.columns[col] {
            return codes
                .get(idx)
                .and_then(|&c| table_flags.get(c as usize))
                .copied()
                .flatten();
        }
    }
    match &book.columns[col] {
        ColumnData::Delta(v) => v.get(idx).map(|&n| n == 1),
        _ => book.columns[col]
            .get_value(idx)
            .filter(|v| !v.is_null())
            .map(flag_is_true),
    }
}

#[inline]
fn eval_shipping_mode(
    book: &ColumnarBook,
    plan: &ShapePlan,
    hints: &[ColHints],
    pos: &[usize],
    seller_meta: Option<&SellerMeta>,
) -> Option<&'static str> {
    if seller_meta.is_some_and(|m| m.ready_match) {
        return Some("one_day_ready");
    }
    if plan.user_inline.present {
        for c in plan.user_inline.ready_cols.into_iter().flatten() {
            if col_ready_match(book, hints, pos, c) {
                return Some("one_day_ready");
            }
        }
    } else if seller_meta.is_none() && plan.seller_inline.present {
        for c in plan.seller_inline.ready_cols.into_iter().flatten() {
            if col_ready_match(book, hints, pos, c) {
                return Some("one_day_ready");
            }
        }
    }
    for c in plan.prod_ready_cols.into_iter().flatten() {
        if col_ready_match(book, hints, pos, c) {
            return Some("one_day_ready");
        }
    }

    let hub = seller_meta
        .and_then(|m| m.can_sell_via_hub)
        .or_else(|| {
            plan.user_inline
                .can_sell_via_hub
                .and_then(|c| col_flag(book, hints, pos, c))
        })
        .or_else(|| {
            plan.prod_can_sell_via_hub
                .and_then(|c| col_flag(book, hints, pos, c))
        })
        .unwrap_or(false);
    if hub {
        return Some("zero");
    }
    let sealed = seller_meta
        .and_then(|m| m.can_sell_sealed)
        .or_else(|| {
            plan.user_inline
                .can_sell_sealed
                .and_then(|c| col_flag(book, hints, pos, c))
        })
        .or_else(|| {
            plan.prod_can_sell_sealed
                .and_then(|c| col_flag(book, hints, pos, c))
        })
        .unwrap_or(false);
    if sealed {
        return Some("zero");
    }
    None
}

#[inline]
fn eval_quantity(book: &ColumnarBook, plan: &ShapePlan, pos: &[usize]) -> i64 {
    if let Some(c) = plan.quantity {
        let idx = pos[c];
        let is_null = matches!(book.columns[c].get_value(idx), Some(Value::Null));
        if !is_null {
            return book.columns[c].get_i64(idx).unwrap_or(0).max(0);
        }
    }
    if let Some(c) = plan.qty {
        return book.columns[c].get_i64(pos[c]).unwrap_or(0).max(0);
    }
    0
}

#[inline]
fn eval_cur_col(
    book: &ColumnarBook,
    hints: &[ColHints],
    pos: &[usize],
    col: usize,
) -> Option<bool> {
    let idx = pos[col];
    if let Some(ref table_eur) = hints[col].dict_eur {
        if let ColumnData::Dict { codes, .. } = &book.columns[col] {
            return codes
                .get(idx)
                .and_then(|&c| table_eur.get(c as usize))
                .copied()
                .flatten();
        }
    }
    let v = book.columns[col].get_value(idx)?;
    if v.is_null() {
        return None;
    }
    let s = loose_str_cow(v);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.eq_ignore_ascii_case("EUR"))
    }
}

#[inline]
fn is_eur_currency(
    book: &ColumnarBook,
    plan: &ShapePlan,
    hints: &[ColHints],
    pos: &[usize],
) -> bool {
    for c in [plan.price_currency, plan.currency, plan.price_dot_currency]
        .into_iter()
        .flatten()
    {
        if let Some(is_eur) = eval_cur_col(book, hints, pos, c) {
            return is_eur;
        }
    }
    true // empty/missing currency defaults to EUR, matching currency_of()
}

#[inline]
fn eval_plain_rat(book: &ColumnarBook, pos: &[usize], col: usize) -> Option<Rat> {
    let idx = pos[col];
    match &book.columns[col] {
        ColumnData::Delta(v) => Rat::new(i128::from(*v.get(idx)?), 1),
        _ => match book.columns[col].get_value(idx)? {
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Rat::new(i128::from(i), 1)
                } else {
                    parse_rat(&n.to_string())
                }
            }
            Value::String(s) => parse_rat(s.trim()),
            _ => None,
        },
    }
}

#[inline]
fn eval_eur_price(book: &ColumnarBook, plan: &ShapePlan, pos: &[usize]) -> Option<Rat> {
    if let Some(c) = plan.price_col {
        if let Some(r) = eval_plain_rat(book, pos, c) {
            return Some(r);
        }
    }
    if let Some(c) = plan.price_amount {
        if let Some(r) = eval_plain_rat(book, pos, c) {
            return Some(r);
        }
    }
    let cents = plan
        .price_cents
        .and_then(|c| book.columns[c].get_i64(pos[c]))
        .or_else(|| {
            plan.price_dot_cents
                .and_then(|c| book.columns[c].get_i64(pos[c]))
        })?;
    Rat::new(i128::from(cents), 100)
}

#[inline]
fn has_nonempty_id(book: &ColumnarBook, plan: &ShapePlan, pos: &[usize]) -> bool {
    for c in [
        plan.id,
        plan.product_id,
        plan.product_id_camel,
        plan.listing_id,
        plan.listing_id_camel,
    ]
    .into_iter()
    .flatten()
    {
        let idx = pos[c];
        match &book.columns[c] {
            ColumnData::Delta(v) => {
                if let Some(&n) = v.get(idx) {
                    return n != 0;
                }
            }
            _ => {
                if let Some(v) = book.columns[c].get_value(idx) {
                    if v.is_null() {
                        continue;
                    }
                    return !loose_str_cow(v).trim().is_empty();
                }
            }
        }
    }
    false
}

#[inline]
fn eval_blueprint_id(
    book: &ColumnarBook,
    plan: &ShapePlan,
    pos: &[usize],
    key_bp: Option<i64>,
) -> Option<i64> {
    plan.blueprint_id
        .and_then(|c| book.columns[c].get_i64(pos[c]))
        .or_else(|| {
            plan.blueprint_id_camel
                .and_then(|c| book.columns[c].get_i64(pos[c]))
        })
        .or(key_bp)
        .filter(|&id| id > 0)
}

fn eval_first_text(
    book: &ColumnarBook,
    pos: &[usize],
    cols: &[Option<usize>],
    max: usize,
) -> String {
    for c in cols.iter().copied().flatten() {
        let idx = pos[c];
        match &book.columns[c] {
            ColumnData::Delta(v) => {
                if let Some(&n) = v.get(idx) {
                    if n == 0 {
                        return String::new();
                    }
                    return truncate_chars(&n.to_string(), max);
                }
            }
            _ => {
                if let Some(v) = book.columns[c].get_value(idx) {
                    if v.is_null() {
                        continue;
                    }
                    return truncate_chars(loose_str_cow(v).trim(), max);
                }
            }
        }
    }
    String::new()
}

fn eval_country(
    book: &ColumnarBook,
    plan: &ShapePlan,
    pos: &[usize],
    seller_meta: Option<&SellerMeta>,
) -> String {
    if let Some(m) = seller_meta {
        if !m.country.is_empty() {
            return m.country.clone();
        }
    } else if plan.user_inline.present {
        let text = eval_first_text(
            book,
            pos,
            &[plan.user_inline.country_code, plan.user_inline.country],
            40,
        );
        if !text.is_empty() {
            return text;
        }
    } else if plan.seller_inline.present {
        let text = eval_first_text(
            book,
            pos,
            &[plan.seller_inline.country_code, plan.seller_inline.country],
            40,
        );
        if !text.is_empty() {
            return text;
        }
    }
    eval_first_text(book, pos, &[plan.prod_seller_country], 40)
}

fn loose_str_cow(value: &Value) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    match value {
        Value::Null | Value::Bool(false) => Cow::Borrowed(""),
        Value::Bool(true) => Cow::Borrowed("true"),
        Value::Number(n) if n.as_i64() == Some(0) || n.as_f64() == Some(0.0) => Cow::Borrowed(""),
        Value::Number(n) => Cow::Owned(n.to_string()),
        Value::String(s) => Cow::Borrowed(s.as_str()),
        _ => Cow::Borrowed(""),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eligibility::eligible_cardtrader;
    use serde_json::json;
    use std::sync::RwLock;

    #[test]
    fn columnar_matches_value_decoder_exactly() {
        let rate = Rat::new(5, 1000).expect("0.005");
        let book = json!({
            "12345": [
                {
                    "id": 9001,
                    "blueprint_id": 12345,
                    "quantity": 2,
                    "price_cents": 450,
                    "price_currency": "EUR",
                    "user": { "id": 7, "username": "normal_zero", "can_sell_via_hub": true, "country_code": "IT" }
                },
                {
                    "id": 9002,
                    "blueprint_id": 12345,
                    "quantity": 1,
                    "price_cents": 450,
                    "price_currency": "EUR",
                    "user": { "id": 8, "username": "One-Day-Ready Shop", "can_sell_via_hub": false, "country_code": "DE" }
                },
                {
                    "id": 9000,
                    "blueprint_id": 12345,
                    "quantity": 3,
                    "price_cents": 450,
                    "price_currency": "EUR",
                    "user": { "id": 7, "username": "normal_zero", "can_sell_via_hub": true, "country_code": "IT" }
                },
                {
                    "id": 9003,
                    "blueprint_id": 12345,
                    "quantity": 1,
                    "price_cents": 1000000,
                    "price_currency": "EUR",
                    "user": { "id": 7, "username": "normal_zero", "can_sell_via_hub": true, "country_code": "IT" }
                },
                {
                    "id": 9004,
                    "blueprint_id": 12345,
                    "quantity": 4,
                    "price_cents": 200,
                    "price_currency": "USD",
                    "user": { "id": 7, "username": "normal_zero", "can_sell_via_hub": true, "country_code": "IT" }
                },
                {
                    "id": 9005,
                    "blueprint_id": 12345,
                    "quantity": 5,
                    "price_cents": 100,
                    "price_currency": "EUR",
                    "user": { "id": 9, "username": "non_zero", "can_sell_via_hub": false, "country_code": "FR" }
                }
            ],
            "67890": [
                {
                    "id": 7001,
                    "quantity": 3,
                    "price": { "cents": 1299, "currency": "EUR" },
                    "user": { "id": 10, "username": "sealed_seller", "can_sell_sealed_with_ct_zero": true, "country_code": "DK" }
                }
            ]
        });

        let sellers = RwLock::new(Sellers::in_memory());
        let bytes = ctbook::write_with_sellers(&book, 4, &sellers).expect("write ctb2");
        let sellers = sellers.into_inner().unwrap();
        let seller_index = SellerIndex::from_sellers(&sellers);
        let col_book = ctbook::read_columnar(&bytes).expect("read columnar");

        let mut col_tallies = HashMap::new();
        absorb_columnar(&col_book, Some(&seller_index), rate, &mut col_tallies).expect("absorb");

        let decoded = ctbook::read_with_sellers(&bytes, &sellers).expect("read value");
        let mut ref_tallies: HashMap<i64, Tally> = HashMap::new();
        for (k, rows) in decoded.as_object().unwrap() {
            for p in rows.as_array().unwrap() {
                if let Some(offer) = eligible_cardtrader(p, k, rate) {
                    ref_tallies
                        .entry(offer.blueprint_id)
                        .and_modify(|t| t.push(offer.clone()))
                        .or_insert_with(|| Tally::from_first(offer));
                }
            }
        }

        assert_eq!(col_tallies.len(), ref_tallies.len());
        for (bp, ref_t) in &ref_tallies {
            let rw = ref_t.winner();
            let cw = col_tallies.get(bp).expect("bp present").winner();
            assert_eq!(cw.blueprint_id, rw.blueprint_id);
            assert_eq!(cw.price_pkn, rw.price_pkn);
            assert_eq!(cw.price_eur, rw.price_eur);
            assert_eq!(cw.listing_id, rw.listing_id);
            assert_eq!(cw.product_id, rw.product_id);
            assert_eq!(cw.listing_count, rw.listing_count);
            assert_eq!(cw.quantity_sum, rw.quantity_sum);
            assert_eq!(cw.country, rw.country);
            assert_eq!(cw.shipping_mode, rw.shipping_mode);
        }
    }
}
