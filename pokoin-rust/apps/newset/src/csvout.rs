//! The nine-column CSV `scripts/western-gpu-ocr.py --csv` reads through
//! `load_csv` in `scripts/western-full-ocr.py`, and nothing else.
//!
//! `load_csv` unpacks exactly nine values per row, so a row with a hole would
//! raise; the quoting below is what `csv.writer` with its default
//! `QUOTE_MINIMAL` dialect produces, which is what `csv.reader` accepts back.

/// `csv.QUOTE_MINIMAL`: a field is quoted when it holds the delimiter, the quote
/// character, or a line terminator. Quotes inside double up.
pub fn field(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let needs_quotes = value.chars().any(|c| matches!(c, ',' | '"' | '\n' | '\r'));
    if !needs_quotes {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// One row, no header, `\n` terminated (which `csv.reader` accepts as well as
/// the `\r\n` its writer would have used).
pub fn row(fields: &[&str]) -> String {
    let mut out = fields
        .iter()
        .map(|value| field(value))
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    out
}

/// The basename of a CDN object key, without any query string: exactly what
/// `attach_paths` looks up in its `by_name` index of the leftovers directory.
pub fn image_name(object_key: &str) -> String {
    let key = object_key.split('?').next().unwrap_or_default();
    match key.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => key.to_string(),
    }
}
