//! The `COPY … FROM STDIN` body: one row per line, fields tab-separated, the
//! PostgreSQL text format's own `\N` for a NULL.
//!
//! Only this module decides how a value is escaped, so what `sql` writes and what a
//! reader of the same format reads back cannot drift apart.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

use crate::prices::PRICE_KEYS;
use crate::tree::Row;

/// The text format's NULL.
pub const NULL: &str = r"\N";

/// The line that ends the body.
pub const END: &str = "\\.";

/// The columns of the staging table and of the `COPY`, in the order [`row_line`]
/// writes them.
pub const COLUMNS: &str = "observed_on, category_id, group_id, product_id, subtype, low_price, \
                           mid_price, high_price, market_price, direct_low_price";

/// The number of columns, which a row must match.
pub const FIELDS: usize = PRICE_KEYS.len() + 5;

/// A text-format field: only what would otherwise end a field or a line is escaped,
/// and the backslash that escapes it is escaped first.
pub fn escape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    for c in field.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\u{08}' => out.push_str(r"\b"),
            '\u{0b}' => out.push_str(r"\v"),
            '\u{0c}' => out.push_str(r"\f"),
            other if (other as u32) < 0x20 => out.push_str(&format!("\\{:03o}", other as u32)),
            other => out.push(other),
        }
    }
    out
}

/// One row as one line of the body: the ten columns `COLUMNS` names, in that
/// order, without its newline.
pub fn row_line(row: &Row) -> String {
    let mut fields = vec![
        row.day.iso(),
        row.category_id.to_string(),
        row.group_id.to_string(),
        row.price.product_id.to_string(),
        escape(&row.price.subtype),
    ];
    for price in &row.price.prices {
        fields.push(match price {
            Some(number) => number.to_string(),
            None => NULL.to_string(),
        });
    }
    debug_assert_eq!(fields.len(), FIELDS, "a row and the columns drift apart");
    fields.join("\t")
}

/// The `COPY` that opens a body of these rows. The semicolon is not decoration:
/// `psql` only enters copy-from-stdin mode once it has decided the statement is
/// finished, and without it the data lines are read back as SQL.
pub fn copy_head(table: &str) -> String {
    format!("COPY {table} ({COLUMNS}) FROM STDIN;")
}

fn why(error: io::Error) -> String {
    format!("cannot write the import script: {error}")
}

/// The body the run spooled, copied out as it stands, and the line that ends it.
///
/// Streaming it is the point: a month is about twenty million rows, and the script
/// must not have to hold them.
pub fn write_body<R: BufRead, W: Write>(reader: &mut R, out: &mut W) -> Result<(), String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).map_err(why)?;
        if read == 0 {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.truncate(line.len() - 1);
        }
        if line.is_empty() {
            return Err("cannot write the import script: a spooled line is empty".to_string());
        }
        out.write_all(&line).map_err(why)?;
        out.write_all(b"\n").map_err(why)?;
    }
    out.write_all(END.as_bytes()).map_err(why)?;
    out.write_all(b"\n").map_err(why)
}

/// The spooled rows, streamed into `out` between the `COPY` and its terminator.
pub fn write_script_body<W: Write>(spool: &Path, out: &mut W) -> Result<(), String> {
    let shown = spool.display().to_string();
    let file = File::open(spool).map_err(|error| format!("{shown}: {error}"))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    write_body(&mut reader, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::Day;
    use crate::prices::PriceRow;
    use serde_json::Number;
    use std::io::Cursor;

    /// A row of the given price texts, as the file wrote them; `null` is no price.
    fn price(prices: &[&str]) -> PriceRow {
        PriceRow {
            product_id: 190087,
            subtype: "Normal".to_string(),
            prices: prices
                .iter()
                .map(|text| {
                    if *text == "null" {
                        None
                    } else {
                        Some(serde_json::from_str::<Number>(text).expect("a JSON number"))
                    }
                })
                .collect(),
        }
    }

    fn line_of(price: &PriceRow) -> String {
        row_line(&Row {
            day: Day::exact("2024-02-08"),
            category_id: 3,
            group_id: 100_000,
            price,
        })
    }

    fn fields(price: &PriceRow) -> Vec<String> {
        line_of(price).split('\t').map(str::to_string).collect()
    }

    #[test]
    fn a_row_is_the_ten_columns_the_staging_table_holds() {
        let one = price(&["14.64", "3", "0.01", "null", "null"]);
        assert_eq!(
            line_of(&one),
            "2024-02-08\t3\t100000\t190087\tNormal\t14.64\t3\t0.01\t\\N\t\\N"
        );
        assert_eq!(fields(&one).len(), FIELDS);
    }

    #[test]
    fn a_number_is_printed_as_the_file_wrote_it() {
        let one = price(&["3", "0.1", "1000", "0", "14.64"]);
        assert_eq!(fields(&one)[5..].join("|"), "3|0.1|1000|0|14.64");
    }

    #[test]
    fn the_forms_a_reader_accepts_are_printed_as_the_file_wrote_them() {
        let one = price(&["1e-7", "-0.0", "3.0", "-14.64", "18446744073709551615"]);
        assert_eq!(
            fields(&one)[5..].join("|"),
            "1e-7|-0.0|3.0|-14.64|18446744073709551615"
        );
        assert_eq!(line_of(&one).split('\t').count(), FIELDS);
    }

    #[test]
    fn the_copy_head_is_a_statement_psql_can_end() {
        assert_eq!(
            copy_head("tcgcsv_archive_rows"),
            "COPY tcgcsv_archive_rows (observed_on, category_id, group_id, product_id, \
             subtype, low_price, mid_price, high_price, market_price, direct_low_price) \
             FROM STDIN;"
        );
    }

    #[test]
    fn the_columns_are_the_fields_a_row_writes() {
        assert_eq!(COLUMNS.split(", ").count(), FIELDS);
        let one = price(&["1", "2", "3", "4", "5"]);
        assert_eq!(fields(&one).len(), COLUMNS.split(", ").count());
    }

    #[test]
    fn a_subtype_that_holds_a_separator_holds_it_escaped() {
        let mut odd = price(&["null", "null", "null", "null", "null"]);
        odd.subtype = format!("a\tb\\c{}", '"');
        let shown = fields(&odd);
        assert_eq!(shown.len(), FIELDS);
        assert_eq!(shown[4], format!(r"a\tb\\c{}", '"'));
    }

    #[test]
    fn a_subtype_that_holds_a_line_break_still_makes_one_line() {
        let mut odd = price(&["null", "null", "null", "null", "null"]);
        odd.subtype = String::from("a\nb\rc\u{8}d\u{1}");
        assert_eq!(line_of(&odd).lines().count(), 1);
        assert_eq!(fields(&odd)[4], r"a\nb\rc\bd\001");
    }

    #[test]
    fn an_empty_field_is_a_value_and_the_marker_is_the_null_marker() {
        assert_eq!(escape(""), "");
        assert_eq!(escape(r"\N"), r"\\N");
    }

    #[test]
    fn the_body_ends_where_the_rows_do() {
        let spooled = "2024-02-08\t3\t1\t1\tX\t\\N\t\\N\t\\N\t\\N\t\\N\n";
        let mut out = Vec::new();
        write_body(&mut Cursor::new(spooled.as_bytes()), &mut out).expect("a body");
        assert_eq!(String::from_utf8_lossy(&out), format!("{spooled}{END}\n"));
    }

    #[test]
    fn a_last_row_without_its_newline_is_still_a_row() {
        let mut out = Vec::new();
        write_body(&mut Cursor::new(b"a\tb"), &mut out).expect("a body");
        assert_eq!(String::from_utf8_lossy(&out), "a\tb\n\\.\n");
    }

    #[test]
    fn no_rows_at_all_is_a_body_that_only_ends() {
        let mut out = Vec::new();
        write_body(&mut Cursor::new(b""), &mut out).expect("an empty body");
        assert_eq!(String::from_utf8_lossy(&out), format!("{END}\n"));
    }
}
