//! The import script: one statement per piece, in the order `psql` has to run them,
//! with a place for the spooled rows to be streamed into.
//!
//! Nothing here connects anywhere. The month has been read and checked before these
//! lines exist, so the script only states what the database is to do with rows it is
//! already handed.

use crate::dates::{Day, Month};
use crate::{copy, STAGING_FILES, STAGING_PAIRS, STAGING_ROWS};

/// A script as the pieces `run` writes out in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// SQL, one or more statements, ending with its semicolon and newline.
    Sql(String),
    /// The `COPY` body: the spool file's lines, then the line that ends them.
    Rows,
}

/// One day the script imports, as the report is to name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub day: Day,
    pub name: String,
    /// The archive's SHA-256, or `None` for a day that came from an unpacked tree.
    pub sha256: Option<String>,
}

/// Everything the script needs beyond the rows themselves.
#[derive(Clone, Debug)]
pub struct Plan {
    pub month: Month,
    pub source: String,
    /// The run's start, UTC, ISO 8601: the import row's `started_at`.
    pub started_at: String,
    /// The month's `archive_signature`.
    pub signature: String,
    /// The days imported, in date order, none of them skipped.
    pub files: Vec<File>,
    /// The days `--skip-days` left out, in date order.
    pub skipped: Vec<Day>,
}

/// The statements of a script, in order: each line of `body` on its own line, and the
/// whole ending with a newline.
fn statement(body: &[String]) -> Part {
    Part::Sql(format!("{}\n", body.join("\n")))
}

fn sql(body: &[&str]) -> Part {
    statement(&body.iter().map(|line| line.to_string()).collect::<Vec<_>>())
}

/// The partition of `historical_prices` one month writes to.
pub fn partition(month: Month) -> String {
    format!("historical_prices_{}", stamp(month))
}

/// `YYYY_MM`, the suffix a partition and its two indexes carry.
fn stamp(month: Month) -> String {
    format!("{:04}_{:02}", month.year, month.number)
}

/// A SQL string literal: a quote at each end, every quote inside it doubled.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

impl Plan {
    /// `YYYY-MM-01`, the month's own day: `history_month_imports.month` and the
    /// partition's lower bound.
    fn first(&self) -> String {
        self.month.first().iso()
    }

    /// The day after the month, which is the partition's exclusive upper bound.
    fn last_exclusive(&self) -> String {
        self.month.first_of_next().iso()
    }

    fn month_date(&self) -> String {
        format!("DATE {}", quote(&self.first()))
    }

    /// 1. A month is imported once from one source, and the script says so itself
    ///    rather than leaving a partition whose contents nobody recorded.
    fn refuse_existing(&self) -> Part {
        sql(&[
            "DO $tcgcsv_archive$",
            "BEGIN",
            "    IF EXISTS (SELECT 1 FROM history_month_imports",
            &format!(
                "               WHERE month = {} AND source = {}) THEN",
                self.month_date(),
                quote(&self.source)
            ),
            &format!(
                "        RAISE EXCEPTION 'month {} is already imported from source %, so this \
                 script will not replace it',",
                self.month.iso()
            ),
            &format!("            {};", quote(&self.source)),
            "    END IF;",
            "END",
            "$tcgcsv_archive$;",
        ])
    }

    /// 2. The month's partition, with the two indexes every partition of this table
    ///    has.
    fn partition(&self) -> Vec<Part> {
        let table = partition(self.month);
        vec![
            sql(&[
                &format!("CREATE TABLE IF NOT EXISTS {table} PARTITION OF historical_prices"),
                &format!(
                    "    FOR VALUES FROM ({}) TO ({});",
                    quote(&self.first()),
                    quote(&self.last_exclusive())
                ),
            ]),
            sql(&[
                &format!("CREATE INDEX IF NOT EXISTS {table}_group_date"),
                &format!("    ON {table} (category_id, group_id, observed_on);"),
            ]),
            sql(&[
                &format!("CREATE INDEX IF NOT EXISTS {table}_product_date"),
                &format!("    ON {table} (category_id, product_id, observed_on);"),
            ]),
        ]
    }

    /// 3. The staging table the rows are copied into, which the commit drops.
    fn staging(&self) -> Part {
        sql(&[
            &format!("CREATE TEMP TABLE {STAGING_ROWS} ("),
            "    observed_on date NOT NULL,",
            "    category_id integer NOT NULL,",
            "    group_id integer NOT NULL,",
            "    product_id bigint NOT NULL,",
            "    subtype text NOT NULL,",
            "    low_price numeric,",
            "    mid_price numeric,",
            "    high_price numeric,",
            "    market_price numeric,",
            "    direct_low_price numeric",
            ") ON COMMIT DROP;",
        ])
    }

    /// The month's days as a VALUES list, which is where the report reads a day's
    /// file name and hash from.
    fn files(&self) -> Part {
        let rows = self
            .files
            .iter()
            .map(|file| {
                let sha = match &file.sha256 {
                    Some(sha) => quote(sha),
                    None => "NULL".to_string(),
                };
                format!(
                    "    ({}, {}, {sha})",
                    quote(&file.day.iso()),
                    quote(&file.name)
                )
            })
            .collect::<Vec<_>>();
        let mut body = vec![
            format!("CREATE TEMP TABLE {STAGING_FILES} ON COMMIT DROP AS"),
            "SELECT CAST(v.day AS date) AS observed_on,".to_string(),
            "       CAST(v.name AS text) AS archive_file,".to_string(),
            "       CAST(v.sha AS text) AS archive_sha256".to_string(),
            "FROM (VALUES".to_string(),
        ];
        for (index, row) in rows.iter().enumerate() {
            let last = index + 1 == rows.len();
            body.push(if last {
                format!("{row}) AS v (day, name, sha);")
            } else {
                format!("{row},")
            });
        }
        statement(&body)
    }

    /// 4. The pairs the month's rows hold, minus every pair some source already
    ///    covers for this month.
    fn pairs(&self) -> Vec<Part> {
        vec![
            sql(&[
                &format!("CREATE TEMP TABLE {STAGING_PAIRS} ON COMMIT DROP AS"),
                &format!("SELECT DISTINCT observed_on, category_id FROM {STAGING_ROWS};"),
            ]),
            sql(&[
                &format!("DELETE FROM {STAGING_PAIRS} AS p"),
                "USING history_month_imports AS h",
                &format!("WHERE h.month = {}", self.month_date()),
                "    AND jsonb_typeof(h.report -> 'daily_coverage') = 'array'",
                "    AND EXISTS (",
                "        SELECT 1 FROM jsonb_array_elements(h.report -> 'daily_coverage') \
                 AS covered (element)",
                "        WHERE covered.element ->> 'date' = to_char(p.observed_on, 'YYYY-MM-DD')",
                "          AND jsonb_exists(covered.element -> 'rows', p.category_id::text)",
                "    );",
            ]),
        ]
    }

    /// The days `--skip-days` left out, as the JSON array the report holds.
    fn skipped(&self) -> String {
        if self.skipped.is_empty() {
            return "'[]'::jsonb".to_string();
        }
        let days = self
            .skipped
            .iter()
            .map(|day| format!("({})", quote(&day.iso())))
            .collect::<Vec<_>>()
            .join(", ");
        format!("COALESCE((SELECT jsonb_agg(s.day) FROM (VALUES {days}) AS s (day)), '[]'::jsonb)")
    }

    /// 5 and 6. The rows that are left go to `historical_prices`, and the import row
    /// is built out of those same rows, so what the report counts cannot be more than
    /// what was inserted.
    fn insert(&self) -> Part {
        sql(&[
            "WITH inserted AS (",
            "    INSERT INTO historical_prices (observed_on, category_id, group_id, product_id,",
            "        subtype, low_price, mid_price, high_price, market_price, direct_low_price)",
            "    SELECT r.observed_on, r.category_id, r.group_id, r.product_id, r.subtype,",
            "        r.low_price, r.mid_price, r.high_price, r.market_price, r.direct_low_price",
            &format!("    FROM {STAGING_ROWS} AS r"),
            &format!("    WHERE EXISTS (SELECT 1 FROM {STAGING_PAIRS} AS p"),
            "        WHERE p.observed_on = r.observed_on AND p.category_id = r.category_id)",
            "    RETURNING observed_on, category_id, group_id",
            "),",
            "by_category AS (",
            "    SELECT observed_on, category_id, count(*) AS row_count,",
            "        count(DISTINCT group_id) AS group_count",
            "    FROM inserted GROUP BY observed_on, category_id",
            "),",
            "by_day AS (",
            "    SELECT c.observed_on AS day, f.archive_file AS name, f.archive_sha256 AS sha,",
            "        jsonb_object_agg(c.category_id::text, c.row_count) AS row_counts,",
            "        jsonb_object_agg(c.category_id::text, c.group_count) AS group_counts",
            &format!("    FROM by_category AS c JOIN {STAGING_FILES} AS f"),
            "        ON f.observed_on = c.observed_on",
            "    GROUP BY c.observed_on, f.archive_file, f.archive_sha256",
            ")",
            "INSERT INTO history_month_imports (month, source, archive_signature, report)",
            &format!(
                "SELECT {}, {}, {}, jsonb_build_object(",
                self.month_date(),
                quote(&self.source),
                quote(&self.signature)
            ),
            &format!("    'month', {},", quote(&self.month.iso())),
            "    'days', (SELECT count(*) FROM by_day),",
            "    'rows', (SELECT count(*) FROM inserted),",
            &format!("    'started_at', {},", quote(&self.started_at)),
            &format!("    'skipped_days', {},", self.skipped()),
            "    'daily_coverage', COALESCE((",
            "        SELECT jsonb_agg(jsonb_build_object('date', to_char(d.day, 'YYYY-MM-DD'),",
            "            'file', d.name, 'sha256', d.sha, 'rows', d.row_counts,",
            "            'groups', d.group_counts) ORDER BY d.day) FROM by_day AS d",
            "    ), '[]'::jsonb));",
        ])
    }

    /// The whole script, in the order `psql` runs it.
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = vec![sql(&["BEGIN;"]), self.refuse_existing()];
        parts.append(&mut self.partition());
        parts.push(self.staging());
        parts.push(Part::Sql(format!("{}\n", copy::copy_head(STAGING_ROWS))));
        parts.push(Part::Rows);
        parts.push(self.files());
        parts.append(&mut self.pairs());
        parts.push(self.insert());
        parts.push(sql(&["COMMIT;"]));
        parts.push(sql(&[&format!("ANALYZE {};", partition(self.month))]));
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::DEFAULT_SOURCE;
    use crate::dates::parse_month;

    fn plan(month: &str) -> Plan {
        Plan {
            month: parse_month(month).expect("a month of the test's own"),
            source: DEFAULT_SOURCE.to_string(),
            started_at: "2026-12-26T10:00:00Z".to_string(),
            signature: "f".repeat(64),
            files: vec![
                File {
                    day: Day::exact("2024-02-08"),
                    name: "prices-2024-02-08.ppmd.7z".to_string(),
                    sha256: Some("aa".to_string()),
                },
                File {
                    day: Day::exact("2024-02-09"),
                    name: "prices-2024-02-09.ppmd.7z".to_string(),
                    sha256: Some("bb".to_string()),
                },
            ],
            skipped: vec![Day::exact("2024-02-10")],
        }
    }

    fn texts(plan: &Plan) -> Vec<String> {
        plan.parts()
            .iter()
            .map(|part| match part {
                Part::Sql(text) => text.clone(),
                Part::Rows => "<rows>".to_string(),
            })
            .collect()
    }

    /// The statement that starts with `head`, or the whole script in the message.
    fn find(plan: &Plan, head: &str) -> String {
        texts(plan)
            .into_iter()
            .find(|text| text.starts_with(head))
            .unwrap_or_else(|| panic!("no statement starts with {head:?}"))
    }

    #[test]
    fn the_script_runs_the_month_in_the_order_the_import_needs() {
        let parts = texts(&plan("2024-02"));
        let rows = format!("CREATE TEMP TABLE {STAGING_ROWS}");
        let copy = format!("COPY {STAGING_ROWS}");
        let files = format!("CREATE TEMP TABLE {STAGING_FILES}");
        let pairs = format!("CREATE TEMP TABLE {STAGING_PAIRS}");
        let delete = format!("DELETE FROM {STAGING_PAIRS}");
        let wanted = [
            "BEGIN;",
            "DO $tcgcsv_archive$",
            "CREATE TABLE IF NOT EXISTS historical_prices_2024_02",
            "CREATE INDEX IF NOT EXISTS historical_prices_2024_02_group_date",
            "CREATE INDEX IF NOT EXISTS historical_prices_2024_02_product_date",
            rows.as_str(),
            copy.as_str(),
            "<rows>",
            files.as_str(),
            pairs.as_str(),
            delete.as_str(),
            "WITH inserted AS (",
            "COMMIT;",
            "ANALYZE historical_prices_2024_02;",
        ];
        assert_eq!(parts.len(), wanted.len(), "{parts:?}");
        for (index, head) in wanted.iter().enumerate() {
            assert!(
                parts[index].starts_with(head),
                "statement {index} is {head:?}, got {:?}",
                parts[index]
            );
        }
    }

    #[test]
    fn both_days_of_the_month_are_named_with_their_hashes() {
        let files = find(
            &plan("2024-02"),
            &format!("CREATE TEMP TABLE {STAGING_FILES}"),
        );
        assert!(
            files.contains("('2024-02-08', 'prices-2024-02-08.ppmd.7z', 'aa')"),
            "{files}"
        );
        assert!(
            files.contains("('2024-02-09', 'prices-2024-02-09.ppmd.7z', 'bb')"),
            "{files}"
        );
        assert!(
            files.find("2024-02-08") < files.find("2024-02-09"),
            "{files}"
        );
    }

    #[test]
    fn the_report_counts_only_what_the_insert_returned() {
        let insert = find(&plan("2024-02"), "WITH inserted AS (");
        for wanted in [
            "INSERT INTO history_month_imports (month, source, archive_signature, report)",
            "RETURNING observed_on, category_id, group_id",
            "'days', (SELECT count(*) FROM by_day),",
            "'rows', (SELECT count(*) FROM inserted),",
            "'started_at', '2026-12-26T10:00:00Z',",
            "'skipped_days', COALESCE((SELECT jsonb_agg(s.day) FROM (VALUES ('2024-02-10')",
            "'daily_coverage', COALESCE((",
            "jsonb_object_agg(c.category_id::text, c.row_count) AS row_counts,",
            "jsonb_object_agg(c.category_id::text, c.group_count) AS group_counts",
            "ORDER BY d.day) FROM by_day AS d",
        ] {
            assert!(insert.contains(wanted), "{wanted} → {insert}");
        }
        assert!(!insert.contains("FROM historical_prices"), "{insert}");
    }

    #[test]
    fn a_covered_pair_of_any_source_is_left_out_of_the_month() {
        let delete = find(&plan("2024-02"), &format!("DELETE FROM {STAGING_PAIRS}"));
        for wanted in [
            "USING history_month_imports AS h",
            "WHERE h.month = DATE '2024-02-01'",
            "jsonb_typeof(h.report -> 'daily_coverage') = 'array'",
            "covered.element ->> 'date' = to_char(p.observed_on, 'YYYY-MM-DD')",
            "jsonb_exists(covered.element -> 'rows', p.category_id::text)",
        ] {
            assert!(delete.contains(wanted), "{wanted} → {delete}");
        }
    }

    #[test]
    fn a_month_already_imported_from_this_source_refuses_the_script() {
        let guard = find(&plan("2024-02"), "DO ");
        for wanted in [
            "WHERE month = DATE '2024-02-01' AND source = 'tcgcsv-archive'",
            "RAISE EXCEPTION 'month 2024-02 is already imported from source",
        ] {
            assert!(guard.contains(wanted), "{wanted} → {guard}");
        }
    }

    #[test]
    fn december_is_partitioned_into_the_next_year() {
        let parts = texts(&plan("2024-12"));
        let create = &parts[2];
        assert!(
            create.contains("CREATE TABLE IF NOT EXISTS historical_prices_2024_12"),
            "{create}"
        );
        assert!(
            create.contains("FOR VALUES FROM ('2024-12-01') TO ('2025-01-01')"),
            "{create}"
        );
        assert!(
            parts[1].contains("WHERE month = DATE '2024-12-01'"),
            "{}",
            parts[1]
        );
        assert_eq!(
            parts.last().expect("a script that ends").trim(),
            "ANALYZE historical_prices_2024_12;"
        );
    }

    #[test]
    fn a_name_of_its_own_holds_its_quotes_doubled() {
        let mut one = plan("2024-02");
        one.source = String::from("tcgcsv'-archive");
        one.files = vec![File {
            day: Day::exact("2024-02-08"),
            name: "prices-'08'.7z".to_string(),
            sha256: None,
        }];
        one.skipped = Vec::new();
        let parts = texts(&one);
        assert!(parts[1].contains("'tcgcsv''-archive'"), "{}", parts[1]);
        let files = &parts[8];
        assert!(
            files.contains("('2024-02-08', 'prices-''08''.7z', NULL)"),
            "{files}"
        );
        let insert = parts
            .iter()
            .find(|text| text.starts_with("WITH "))
            .expect("the insert");
        assert!(insert.contains("'skipped_days', '[]'::jsonb,"), "{insert}");
    }

    #[test]
    fn the_copy_names_every_column_and_no_more() {
        let head = find(&plan("2024-02"), "COPY ");
        assert_eq!(head.trim(), copy::copy_head(STAGING_ROWS));
        for column in copy::COLUMNS.split(", ") {
            assert!(head.contains(column), "{column} → {head}");
        }
    }
}
