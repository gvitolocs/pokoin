//! `job cardtrader-refund-probe --seller=<uid> [--since=YYYY-MM-DD] [--product=<id>[,<id>]]`
//!
//! Shows how a refund looks in a seller's CardTrader orders. One card of a paid
//! order can be refunded while the order stays, and CardTrader's reference does
//! not say what `cancelled_price`, `repurchase_price` and `deleted_at` hold
//! then (the first two held 1 or 0, not an amount, on 2026-12-31). The job reads the orders (GET only, 40 days unless `--since`), writes
//! nothing, and prints a summary, every item with a refund signal and every
//! item of the named products. It prints the fields listed here and no others:
//! never a buyer, an address or a free text.
use super::Options;
use anyhow::{bail, Context, Result};
use pokoin_external::cardtrader::integration;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const DAYS: i64 = 40;
const PAGE: u32 = 100;
const MAX_PAGES: u32 = 50;
/// The order fields a line carries.
const ORDER_FIELDS: [&str; 12] = [
    "id",
    "state",
    "via_cardtrader_zero",
    "created_at",
    "paid_at",
    "sent_at",
    "cancelled_at",
    "credit_added_to_seller_at",
    "seller_total",
    "seller_subtotal",
    "seller_fee_amount",
    "size",
];
/// The item fields a line carries.
const ITEM_FIELDS: [&str; 10] = [
    "id",
    "product_id",
    "blueprint_id",
    "quantity",
    "bundle",
    "seller_price",
    "cancelled_price",
    "repurchase_price",
    "deleted_at",
    "hub_pending_order_id",
];
/// Item fields that say something happened to the sale.
const SIGNALS: [&str; 3] = ["cancelled_price", "repurchase_price", "deleted_at"];
/// An amount field in cents, an item's price times its copies.
fn cents(source: &Value, field: &str) -> i64 {
    let amount = source.get(field).and_then(|value| value.get("cents"));
    amount.and_then(Value::as_i64).unwrap_or(0)
}

fn item_cents(item: &Value) -> i64 {
    cents(item, "seller_price") * item.get("quantity").and_then(Value::as_i64).unwrap_or(1)
}

/// The states of an order on its normal way.
const NORMAL_STATES: [&str; 6] = ["hub_pending", "closed", "paid", "sent", "arrived", "done"];

/// Whether a field says something: an absent, empty or zero one does not. An
/// amount is an object with `cents`.
fn says(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => fields
            .get("cents")
            .map_or(!fields.is_empty(), |cents| says(Some(cents))),
    }
}

/// An amount as its cents and currency, a plain value as it is.
fn plain(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            json!({ "cents": fields.get("cents"), "currency": fields.get("currency") })
        }
        Value::Array(items) => json!(items.len()),
        other => other.clone(),
    }
}

fn only(source: &Value, fields: &[&str]) -> Value {
    let kept: Map<String, Value> = fields
        .iter()
        .filter_map(|field| Some((field.to_string(), plain(source.get(*field)?))))
        .collect();
    Value::Object(kept)
}

fn id(value: Option<&Value>) -> String {
    super::text(value)
}

struct Probe {
    states: BTreeMap<String, usize>,
    signals: BTreeMap<String, usize>,
    order_fields: BTreeSet<String>,
    item_fields: BTreeSet<String>,
    items: usize,
    /// Per order: what its items add up to, with and without a signal, beside
    /// the amount CardTrader pays the seller for them.
    sums: Vec<Value>,
    lines: Vec<Value>,
}

/// What the orders show. `products` are the product ids that are listed whether
/// or not something happened to them.
fn probe(orders: &[Value], products: &[String]) -> Probe {
    let mut out = Probe {
        states: BTreeMap::new(),
        signals: BTreeMap::new(),
        order_fields: BTreeSet::new(),
        item_fields: BTreeSet::new(),
        items: 0,
        sums: Vec::new(),
        lines: Vec::new(),
    };
    for order in orders {
        let state = id(order.get("state"));
        *out.states.entry(state.clone()).or_default() += 1;
        out.order_fields.extend(
            order
                .as_object()
                .into_iter()
                .flat_map(|fields| fields.keys().cloned()),
        );
        let odd_state = !NORMAL_STATES.contains(&state.as_str());
        let (mut quiet, mut marked) = (0, 0);
        for item in order
            .get("order_items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.items += 1;
            out.item_fields.extend(
                item.as_object()
                    .into_iter()
                    .flat_map(|fields| fields.keys().cloned()),
            );
            let mut why: Vec<&str> = SIGNALS
                .into_iter()
                .filter(|field| says(item.get(*field)))
                .collect();
            let sum = if why.is_empty() {
                &mut quiet
            } else {
                &mut marked
            };
            *sum += item_cents(item);
            for field in &why {
                *out.signals.entry(field.to_string()).or_default() += 1;
            }
            if odd_state {
                why.push("order_state");
            }
            if products.contains(&id(item.get("product_id"))) {
                why.push("named_product");
            }
            if !why.is_empty() {
                out.lines.push(json!({
                    "why": why, "order": only(order, &ORDER_FIELDS), "item": only(item, &ITEM_FIELDS),
                }));
            }
        }
        out.sums.push(json!({
            "order": id(order.get("id")), "state": state, "quietCents": quiet, "markedCents": marked,
            "sellerSubtotalCents": cents(order, "seller_subtotal"),
        }));
    }
    out
}

/// `--product=<id>[,<id>]`, digits only.
fn named_products(given: &[String]) -> Result<Vec<String>> {
    super::values_typed(given, &["--product"])?;
    let list = given
        .iter()
        .find_map(|arg| arg.strip_prefix("--product="))
        .unwrap_or("");
    let products: Vec<String> = list
        .split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect();
    if products
        .iter()
        .any(|part| !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        bail!("--product takes CardTrader product ids, separated by commas");
    }
    Ok(products)
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let seller = options
        .seller
        .clone()
        .context("--seller=<uid> is required")?;
    let products = named_products(&options.given)?;
    let from = match &options.since {
        Some(day) if day.len() == 10 && day.bytes().all(|b| b.is_ascii_digit() || b == b'-') => {
            day.clone()
        }
        Some(day) => bail!("--since takes a day as YYYY-MM-DD, not {day}"),
        None => {
            pokoin_external::time_util::utc_day_key_from_ms(super::now_ms() - DAYS * 86_400_000)
        }
    };
    let state = pokoin_external::DomainState::from_env(2).await?;
    let doc = integration::read_integration_doc(state.firestore.as_ref(), &seller).await?;
    if !doc.exists || doc.data["enabled"] != true {
        bail!("this seller has no connected CardTrader account");
    }
    let token = integration::token_from_doc(&doc)?;
    let orders = state
        .cardtrader
        .fetch_seller_orders(&token, &from, "", PAGE, MAX_PAGES)
        .await
        .map_err(|e| anyhow::anyhow!("seller orders unreadable ({})", e.message))?;
    let found = probe(&orders, &products);
    println!(
        "{}",
        json!({
            "job": "cardtrader-refund-probe", "from": from, "orders": orders.len(), "items": found.items,
            "complete": orders.len() < (PAGE * MAX_PAGES) as usize,
            "states": found.states, "signals": found.signals, "sums": found.sums,
            "orderFields": found.order_fields, "itemFields": found.item_fields,
        })
    );
    for line in &found.lines {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(state: &str, item: Value) -> Value {
        json!({
            "id": 1, "state": state, "buyer": {"username": "someone"}, "seller_note": "private words",
            "order_shipping_address": {"name": "someone"},
            "seller_total": {"cents": 900, "currency": "EUR", "formatted": "9 €"},
            "order_items": [item],
        })
    }

    #[test]
    fn only_items_with_a_signal_or_a_name_are_listed() {
        let quiet = json!({"id": 5, "product_id": 70, "seller_price": {"cents": 300}, "cancelled_price": {"cents": 0}, "deleted_at": null});
        let refunded = json!({"id": 6, "product_id": 71, "quantity": 2, "seller_price": {"cents": 250}, "cancelled_price": {"cents": 250, "currency": "EUR"}});
        let orders = [
            order("done", quiet.clone()),
            order("done", refunded),
            order("canceled", quiet),
        ];
        let found = probe(&orders, &[]);
        assert_eq!(found.items, 3);
        assert_eq!(found.lines.len(), 2);
        assert_eq!(found.lines[0]["why"], json!(["cancelled_price"]));
        assert_eq!(
            found.lines[0]["item"]["cancelled_price"],
            json!({"cents": 250, "currency": "EUR"})
        );
        assert_eq!(found.lines[1]["why"], json!(["order_state"]));
        assert_eq!(
            found.signals,
            BTreeMap::from([("cancelled_price".to_string(), 1)])
        );
        assert_eq!(found.sums[1]["markedCents"], 500);
        assert_eq!(found.sums[0]["quietCents"], 300);
        assert_eq!(probe(&orders[..1], &["70".to_string()]).lines.len(), 1);
    }

    #[test]
    fn nothing_about_the_buyer_is_printed() {
        let item = json!({"id": 6, "product_id": 71, "deleted_at": "2026-01-02", "description": "private words",
            "properties": {"note": "private words"}, "name": "a card"});
        let found = probe(&[order("lost", item)], &[]);
        let line = found.lines[0].to_string();
        for word in ["someone", "private", "a card"] {
            assert!(!line.contains(word), "{word} in {line}");
        }
    }

    #[test]
    fn products_are_ids() {
        let given = |arg: &str| vec!["--seller=x".to_string(), arg.to_string()];
        assert_eq!(
            named_products(&given("--product=12, 13")).unwrap(),
            ["12", "13"]
        );
        assert!(named_products(&given("--apply")).unwrap().is_empty());
        assert!(named_products(&given("--product=")).is_err());
        assert!(named_products(&given("--product=abc")).is_err());
    }
}
