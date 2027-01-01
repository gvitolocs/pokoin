//! Reads `ProductsAndPrices.csv.gz` files from a TCGCSV snapshot directory.
//!
//! Decompresses with the system `gzip` binary to avoid adding a new crate
//! dependency to `pokoin-api`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

/// One product from a snapshot CSV, with duplicate finish rows merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Product {
    pub product_id: i64,
    pub category_id: i32,
    pub name: String,
    pub clean_name: String,
    pub ext: BTreeMap<String, String>,
}

impl Product {
    pub fn ext_str(&self, key: &str) -> &str {
        self.ext.get(key).map(String::as_str).unwrap_or("")
    }

    /// Merge another finish row of the same product without overwriting values
    /// already present.
    fn merge(&mut self, other: Product) {
        if self.category_id == 0 && other.category_id != 0 {
            self.category_id = other.category_id;
        }
        if self.name.is_empty() && !other.name.is_empty() {
            self.name = other.name;
        }
        if self.clean_name.is_empty() && !other.clean_name.is_empty() {
            self.clean_name = other.clean_name;
        }
        for (key, value) in other.ext {
            if !value.is_empty() {
                self.ext.entry(key).or_insert(value);
            }
        }
    }
}

/// Find every `(category_id, raw/<category>/<group>/ProductsAndPrices.csv.gz)` for `categories`.
pub fn category_files(snapshot_dir: &Path, categories: &[i32]) -> Result<Vec<(i32, PathBuf)>> {
    let mut files = Vec::new();
    for &cat in categories {
        let cat_dir = snapshot_dir.join("raw").join(cat.to_string());
        if !cat_dir.is_dir() {
            continue;
        }
        let mut group_paths = Vec::new();
        for entry in fs::read_dir(&cat_dir)
            .with_context(|| format!("read snapshot category {}", cat_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path().join("ProductsAndPrices.csv.gz");
            if path.is_file() {
                group_paths.push((cat, path));
            }
        }
        group_paths.sort_by(|a, b| a.1.cmp(&b.1));
        files.extend(group_paths);
    }
    Ok(files)
}

/// Load and deduplicate all products across `categories`.
pub fn load_categories(snapshot_dir: &Path, categories: &[i32]) -> Result<BTreeMap<i64, Product>> {
    let mut products: BTreeMap<i64, Product> = BTreeMap::new();
    for (cat, file) in category_files(snapshot_dir, categories)? {
        let text = decompress_gz(&file)?;
        for mut product in
            parse_csv(&text).with_context(|| format!("parse snapshot CSV {}", file.display()))?
        {
            product.category_id = cat;
            products
                .entry(product.product_id)
                .and_modify(|held| held.merge(product.clone()))
                .or_insert(product);
        }
    }
    Ok(products)
}

fn decompress_gz(path: &Path) -> Result<String> {
    let output = Command::new("gzip")
        .arg("-dc")
        .arg(path)
        .output()
        .with_context(|| format!("spawn gzip for {}", path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("gzip -dc failed for {}: {}", path.display(), stderr.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parse a TCGCSV `ProductsAndPrices.csv` document into deduplicated products.
pub fn parse_csv(input: &str) -> Result<Vec<Product>> {
    let rows = read_records(input)?;
    let Some(header) = rows.first() else {
        return Ok(Vec::new());
    };
    let mut id_idx = None;
    let mut name_idx = None;
    let mut clean_idx = None;
    let mut ext_cols: Vec<(usize, String)> = Vec::new();
    for (idx, raw) in header.iter().enumerate() {
        let col = raw.trim().trim_start_matches('\u{feff}');
        match col {
            "productId" => id_idx = Some(idx),
            "name" => name_idx = Some(idx),
            "cleanName" => clean_idx = Some(idx),
            c if c.starts_with("ext") => ext_cols.push((idx, c.to_string())),
            _ => {}
        }
    }
    let Some(id_idx) = id_idx else {
        bail!("CSV header missing productId column");
    };
    let mut by_id: BTreeMap<i64, Product> = BTreeMap::new();
    for record in rows.iter().skip(1) {
        let Some(id_raw) = record.get(id_idx) else {
            continue;
        };
        let Ok(product_id) = id_raw.trim().parse::<i64>() else {
            continue;
        };
        let name = name_idx
            .and_then(|i| record.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let clean_name = clean_idx
            .and_then(|i| record.get(i))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let mut ext = BTreeMap::new();
        for (idx, key) in &ext_cols {
            if let Some(val) = record.get(*idx) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    ext.insert(key.clone(), trimmed.to_string());
                }
            }
        }
        let product = Product {
            product_id,
            category_id: 0,
            name,
            clean_name,
            ext,
        };
        by_id
            .entry(product_id)
            .and_modify(|held| held.merge(product.clone()))
            .or_insert(product);
    }
    Ok(by_id.into_values().collect())
}

/// Minimal RFC-4180 CSV parser supporting quoted fields, `""` escapes, and
/// embedded newlines.
fn read_records(input: &str) -> Result<Vec<Vec<String>>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => in_quotes = true,
            ',' => {
                record.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                record.push(std::mem::take(&mut field));
                if record.len() > 1 || !record[0].is_empty() {
                    records.push(std::mem::take(&mut record));
                } else {
                    record.clear();
                }
            }
            '\n' => {
                record.push(std::mem::take(&mut field));
                if record.len() > 1 || !record[0].is_empty() {
                    records.push(std::mem::take(&mut record));
                } else {
                    record.clear();
                }
            }
            _ => field.push(c),
        }
    }
    if in_quotes {
        bail!("unterminated quoted CSV field");
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        if record.len() > 1 || !record[0].is_empty() {
            records.push(record);
        }
    }
    Ok(records)
}
