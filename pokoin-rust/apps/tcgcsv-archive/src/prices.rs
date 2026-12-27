//! One `prices` file of a TCGCSV archive: its JSON, turned into the rows the
//! import takes from it.
//!
//! Every answer that is not a row the tables can hold is an error naming the file
//! it came from, because a row that is quietly dropped would be a day of prices
//! nobody can see is missing.

use std::fs;
use std::path::Path;

use serde_json::{Map, Number, Value};

/// The five price keys of a result, in the order the staging table's columns and
/// the `COPY` line use them.
pub const PRICE_KEYS: [&str; 5] = [
    "lowPrice",
    "midPrice",
    "highPrice",
    "marketPrice",
    "directLowPrice",
];

/// One element of a `prices` file's `results`.
#[derive(Clone, Debug)]
pub struct PriceRow {
    pub product_id: i64,
    pub subtype: String,
    /// The prices in `PRICE_KEYS` order; `None` is a SQL NULL, which is also what
    /// a `null` and an absent key both mean.
    pub prices: Vec<Option<Number>>,
}

/// What a JSON value is, in the words an error uses for it.
fn shape(value: Option<&Value>) -> String {
    match value {
        None => "absent".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(_)) => "a boolean".to_string(),
        Some(Value::Number(_)) => "a number".to_string(),
        Some(Value::String(_)) => "a string".to_string(),
        Some(Value::Array(_)) => "an array".to_string(),
        Some(Value::Object(_)) => "an object".to_string(),
    }
}

/// An integer that is stored as one: `190087` is, `190087.0` and `"190087"` are not.
fn integer(item: &Map<String, Value>, key: &str) -> Option<i64> {
    let number = item.get(key).and_then(Value::as_number)?;
    if number.is_i64() || number.is_u64() {
        number.as_i64()
    } else {
        None
    }
}

fn price(
    item: &Map<String, Value>,
    key: &str,
    at: &str,
    shown: &str,
) -> Result<Option<Number>, String> {
    match item.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => Ok(Some(number.clone())),
        Some(other) => Err(format!(
            "{shown}: {at} holds {key}, which is neither a number nor null ({})",
            shape(Some(other))
        )),
    }
}

fn row_at(item: &Value, index: usize, shown: &str) -> Result<PriceRow, String> {
    let Some(item) = item.as_object() else {
        return Err(format!(
            "{shown}: results[{index}] is not an object ({})",
            shape(Some(item))
        ));
    };
    let at = format!("results[{index}]");
    let product_id = integer(item, "productId").ok_or_else(|| {
        format!(
            "{shown}: {at} has no integer productId ({})",
            shape(item.get("productId"))
        )
    })?;
    let subtype = match item.get("subTypeName") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        other => {
            return Err(format!(
                "{shown}: {at} has no subTypeName to store ({})",
                shape(other)
            ))
        }
    };
    let mut prices = Vec::with_capacity(PRICE_KEYS.len());
    for key in PRICE_KEYS {
        prices.push(price(item, key, &at, shown)?);
    }
    Ok(PriceRow {
        product_id,
        subtype,
        prices,
    })
}

/// One `prices` file read into its rows. `shown` is how an error names the file.
///
/// `results` may be empty, which is a day this group had nothing to say about and
/// not a failure.
pub fn read_prices_file(path: &Path, shown: &str) -> Result<Vec<PriceRow>, String> {
    let text =
        fs::read_to_string(path).map_err(|error| format!("{shown}: cannot be read ({error})"))?;
    let root: Value = match serde_json::from_str(&text) {
        Ok(root) => root,
        Err(error) => return Err(format!("{shown}: is not valid JSON ({error})")),
    };
    let Some(root) = root.as_object() else {
        return Err(format!(
            "{shown}: is not a JSON object ({})",
            shape(Some(&root))
        ));
    };
    if root.get("success") != Some(&Value::Bool(true)) {
        return Err(format!(
            "{shown}: success is not true ({})",
            shape(root.get("success"))
        ));
    }
    let Some(results) = root.get("results") else {
        return Err(format!("{shown}: results is not an array (absent)"));
    };
    let Some(results) = results.as_array() else {
        return Err(format!(
            "{shown}: results is not an array ({})",
            shape(root.get("results"))
        ));
    };
    let mut rows = Vec::with_capacity(results.len());
    for (index, item) in results.iter().enumerate() {
        rows.push(row_at(item, index, shown)?);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::Day;
    use crate::tree::Locator;
    use std::path::PathBuf;

    struct Gone(PathBuf);

    impl Gone {
        fn new() -> Gone {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "pokoin-tcgcsv-archive-prices-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("a temp folder the test can write");
            Gone(dir)
        }
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// How the tree names a file inside one day of one archive.
    fn shown() -> String {
        let day = Day::exact("2024-02-08");
        Locator::day("prices-2024-02-08.ppmd.7z", day).prices(3, 100_000)
    }

    fn read(body: &str) -> Result<Vec<PriceRow>, String> {
        let root = Gone::new();
        let path = root.0.join("prices");
        fs::write(&path, body).expect("a prices file");
        read_prices_file(&path, &shown())
    }

    /// A file whose `results` holds exactly one element, written as given.
    fn with(element: &str) -> String {
        format!(r#"{{"success": true, "errors": [], "results": [{element}]}}"#)
    }

    /// A file whose `results` holds one element built from the given fields.
    fn one(fields: &str) -> String {
        with(&format!("{{{fields}}}"))
    }

    #[test]
    fn a_result_becomes_one_row() {
        let rows = read(&one(
            r#""productId": 190087, "lowPrice": 14.64, "midPrice": 3,
               "highPrice": 0.01, "marketPrice": null, "subTypeName": "Normal""#,
        ))
        .expect("a well formed file");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].product_id, 190087);
        assert_eq!(rows[0].subtype, "Normal");
        assert_eq!(rows[0].prices.len(), PRICE_KEYS.len());
        let shown: Vec<Option<String>> = rows[0]
            .prices
            .iter()
            .map(|price| price.as_ref().map(Number::to_string))
            .collect();
        assert_eq!(
            shown,
            vec![
                Some("14.64".to_string()),
                Some("3".to_string()),
                Some("0.01".to_string()),
                None,
                None
            ]
        );
    }

    #[test]
    fn an_absent_price_and_a_null_price_are_both_nothing() {
        let rows = read(&one(r#""productId": 1, "subTypeName": "X""#))
            .expect("a file with no price keys at all");
        assert!(rows[0].prices.iter().all(Option::is_none));
    }

    #[test]
    fn an_empty_results_array_is_a_day_that_said_nothing() {
        let rows = read(r#"{"success": true, "errors": [], "results": []}"#).expect("empty");
        assert!(rows.is_empty());
    }

    #[test]
    fn every_refusal_names_the_file_it_came_from() {
        let file = "2024-02-08/3/100000/prices";
        let mut cases: Vec<(String, &str)> = vec![
            (String::from("{"), "is not valid JSON"),
            (
                String::from(r#"{"success": false, "results": []}"#),
                "success is not true",
            ),
            (String::from(r#"{"results": []}"#), "success is not true"),
            (
                String::from(r#"{"success": true}"#),
                "results is not an array",
            ),
            (
                String::from(r#"{"success": true, "results": {}}"#),
                "results is not an array",
            ),
            (String::from(r#"[1, 2]"#), "is not a JSON object"),
        ];
        for (element, reason) in [
            (
                r#""productId": "190087", "subTypeName": "X""#,
                "no integer productId",
            ),
            (
                r#""productId": 190087.0, "subTypeName": "X""#,
                "no integer productId",
            ),
            (r#""subTypeName": "X""#, "no integer productId"),
            (r#""productId": 1"#, "no subTypeName to store"),
            (
                r#""productId": 1, "subTypeName": null"#,
                "no subTypeName to store",
            ),
            (
                r#""productId": 1, "subTypeName": """#,
                "no subTypeName to store",
            ),
            (
                r#""productId": 1, "subTypeName": "X", "lowPrice": "14.64""#,
                "neither a number nor null",
            ),
            (
                r#""productId": 1, "subTypeName": "X", "directLowPrice": false"#,
                "neither a number nor null",
            ),
        ] {
            cases.push((one(element), reason));
        }
        cases.push((with("3"), "is not an object"));
        cases.push((with(r#""a subtype""#), "is not an object"));
        for (body, reason) in cases {
            let error = read(&body).expect_err("a file that should have been refused");
            assert!(error.contains(file), "{body} → {error}");
            assert!(error.contains(reason), "{body} → {error}");
        }
    }
}
