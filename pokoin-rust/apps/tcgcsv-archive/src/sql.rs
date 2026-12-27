//! The import script: one statement per piece, in the order `psql` has to run them,
//! with a place for the spooled rows to be streamed into.
//!
//! Nothing here connects anywhere. The month has been read and checked before these
//! lines exist, so the script only states what the database is to do with rows it is
//! already handed.
//!
//! The price table has no unique constraint, so nothing in the database would notice
//! a month written twice: the script has to notice it itself. Hence the three guards —
//! an import row of this month and source may not exist, no pair the rows are about to
//! fill may already exist in the table, and a month that ends up adding nothing keeps
//! no import row so that it stays importable.

use crate::dates::{Day, Month};
use crate::{copy, STAGING_CLASH, STAGING_FILES, STAGING_PAIRS, STAGING_ROWS};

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
    /// The days of the month that were read, in date order.
    pub files: Vec<File>,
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

    /// The run's own month and source, which every guard and every report of this
    /// script is about.
    fn of_this_run(&self) -> String {
        format!(
            "month = {} AND source = {}",
            self.month_date(),
            quote(&self.source)
        )
    }

    /// The same, of a table the script named `alias`.
    fn of_this_run_as(&self, alias: &str) -> String {
        format!(
            "{alias}.month = {} AND {alias}.source = {}",
            self.month_date(),
            quote(&self.source)
        )
    }

    /// 0. `psql` settings that are not negotiable: a script that stops halfway must
    ///    stop with an error rather than with a commit, the rows are UTF-8, the whole
    ///    month is one transaction, and a lock the site's readers hold is waited for
    ///    only briefly before the run gives up.
    fn preamble(&self) -> Part {
        sql(&[
            r"\set ON_ERROR_STOP on",
            "SET client_encoding = 'UTF8';",
            "BEGIN;",
            "SET LOCAL lock_timeout = '15s';",
        ])
    }

    /// 1. A month is imported once from one source, and the script says so itself
    ///    rather than leaving a partition whose contents nobody recorded.
    fn refuse_existing(&self) -> Part {
        sql(&[
            "DO $tcgcsv_guard$",
            "BEGIN",
            &format!(
                "    IF EXISTS (SELECT 1 FROM history_month_imports WHERE {}) THEN",
                self.of_this_run()
            ),
            &format!(
                "        RAISE EXCEPTION 'month {} is already imported from source %, so this \
                 script will not replace it',",
                self.month.iso()
            ),
            &format!("            {};", quote(&self.source)),
            "    END IF;",
            "END",
            "$tcgcsv_guard$;",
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

    /// 4. The pairs the month's rows hold.
    ///
    /// A pair that is left out is marked with the reason rather than deleted, because
    /// the last statement of the script has to say how many of each kind there were.
    /// The table outlives the commit — which is why a script run twice in one session
    /// has to be able to make it again.
    fn pairs(&self) -> Vec<Part> {
        vec![
            sql(&[&format!("DROP TABLE IF EXISTS pg_temp.{STAGING_PAIRS};")]),
            sql(&[
                &format!("CREATE TEMP TABLE {STAGING_PAIRS} AS"),
                "    SELECT DISTINCT observed_on, category_id, CAST(NULL AS text) AS left_out",
                &format!("    FROM {STAGING_ROWS};"),
            ]),
        ]
    }

    /// 4a. A pair an earlier history import of any source already covers: its rows are
    ///     in the table, and the view already shows them.
    fn left_out_by_history(&self) -> Part {
        sql(&[
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'history'"),
            "WHERE EXISTS (SELECT 1 FROM history_month_imports AS h",
            &format!("    WHERE h.month = {}", self.month_date()),
            "        AND jsonb_typeof(h.report -> 'daily_coverage') = 'array'",
            "        AND EXISTS (",
            "            SELECT 1 FROM jsonb_array_elements(h.report -> 'daily_coverage') \
                 AS covered (element)",
            "            WHERE covered.element ->> 'date' = to_char(p.observed_on, 'YYYY-MM-DD')",
            "              AND jsonb_exists(covered.element -> 'rows', p.category_id::text)))",
            "    AND p.left_out IS NULL;",
        ])
    }

    /// 4b. A pair the daily snapshots hold: the view reads it out of
    ///     `price_observations` already, and those rows are finer than an archive day.
    ///
    /// The snapshot's day is the first ten characters of its timestamp.
    fn left_out_by_snapshot(&self) -> Part {
        sql(&[
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'snapshot'"),
            "WHERE EXISTS (SELECT 1 FROM snapshot_categories AS s",
            "    WHERE substring(s.snapshot_timestamp, 1, 10)",
            "        = to_char(p.observed_on, 'YYYY-MM-DD')",
            "      AND s.category_id = p.category_id)",
            "    AND p.left_out IS NULL;",
        ])
    }

    /// 5. A pair that survived both lists may not have any row in the price table: the
    ///    table cannot refuse a duplicate, so this is where the script notices that
    ///    something else has already put these days in. The scan is bounded to the
    ///    month, so only that partition is read.
    fn refuse_repeated(&self) -> Vec<Part> {
        vec![
            sql(&[
                &format!("CREATE TEMP TABLE {STAGING_CLASH} ON COMMIT DROP AS"),
                &format!("    SELECT p.observed_on, p.category_id FROM {STAGING_PAIRS} AS p"),
                "    WHERE p.left_out IS NULL",
                "      AND EXISTS (SELECT 1 FROM historical_prices AS h",
                &format!(
                    "          WHERE h.observed_on >= {} AND h.observed_on < DATE {}",
                    self.month_date(),
                    quote(&self.last_exclusive())
                ),
                "            AND h.observed_on = p.observed_on",
                "            AND h.category_id = p.category_id);",
            ]),
            sql(&[
                "DO $tcgcsv_repeat$",
                "DECLARE",
                "    how_many integer;",
                "    the_first text;",
                "BEGIN",
                &format!("    SELECT count(*) INTO how_many FROM {STAGING_CLASH};"),
                "    IF how_many > 0 THEN",
                "        SELECT string_agg(to_char(c.observed_on, 'YYYY-MM-DD') || '/category '\
                 || c.category_id, ', ' ORDER BY c.observed_on, c.category_id) INTO the_first",
                &format!("        FROM (SELECT observed_on, category_id FROM {STAGING_CLASH}"),
                "            ORDER BY observed_on, category_id LIMIT 5) AS c;",
                &format!(
                    "        RAISE EXCEPTION 'historical_prices already holds rows for % (day, \
                     category) pairs of month {}, the first up to five are %; the table cannot \
                     refuse a duplicate, so this script stops',",
                    self.month.iso()
                ),
                "            how_many, the_first;",
                "    END IF;",
                "END",
                "$tcgcsv_repeat$;",
            ]),
        ]
    }

    /// 6. The rows whose pair is left go to `historical_prices`, and the import row is
    ///    built out of those same rows, so what the report counts cannot be more than
    ///    what was inserted. A month that inserted nothing gets no import row, which
    ///    leaves it open to be run again.
    fn insert(&self) -> Part {
        sql(&[
            "WITH inserted AS (",
            "    INSERT INTO historical_prices (observed_on, category_id, group_id, product_id,",
            "        subtype, low_price, mid_price, high_price, market_price, direct_low_price)",
            "    SELECT r.observed_on, r.category_id, r.group_id, r.product_id, r.subtype,",
            "        r.low_price, r.mid_price, r.high_price, r.market_price, r.direct_low_price",
            &format!("    FROM {STAGING_ROWS} AS r"),
            &format!("    WHERE EXISTS (SELECT 1 FROM {STAGING_PAIRS} AS p"),
            "        WHERE p.left_out IS NULL",
            "          AND p.observed_on = r.observed_on AND p.category_id = r.category_id)",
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
            "    'daily_coverage', COALESCE((",
            "        SELECT jsonb_agg(jsonb_build_object('date', to_char(d.day, 'YYYY-MM-DD'),",
            "            'file', d.name, 'sha256', d.sha, 'rows', d.row_counts,",
            "            'groups', d.group_counts) ORDER BY d.day) FROM by_day AS d",
            "    ), '[]'::jsonb))",
            // A month that added nothing records nothing, which is what keeps it
            // open to be imported again.
            "WHERE (SELECT count(*) FROM inserted) > 0;",
        ])
    }

    /// 6a. An empty month is worth saying out loud: the rows were copied, checked and
    ///     then left out, and the run commits anyway.
    fn say_nothing(&self) -> Part {
        sql(&[
            "DO $tcgcsv_nothing$",
            "BEGIN",
            &format!(
                "    IF NOT EXISTS (SELECT 1 FROM history_month_imports WHERE {}) THEN",
                self.of_this_run()
            ),
            "        RAISE NOTICE 'month % of source %: no row was inserted into \
             historical_prices, so no row of history_month_imports is written and the \
             month stays open to be imported again',",
            &format!(
                "            {}, {};",
                quote(&self.month.iso()),
                quote(&self.source)
            ),
            "    END IF;",
            "END",
            "$tcgcsv_nothing$;",
        ])
    }

    /// 7. What the database did, printed after the commit: the import row's own counts
    ///    and the two reasons a pair was left out.
    fn report(&self) -> Part {
        sql(&[
            "SELECT",
            &format!("    {} AS month,", quote(&self.month.iso())),
            &format!("    {} AS source,", quote(&self.source)),
            &format!(
                "    COALESCE((SELECT (h.report ->> 'rows')::bigint FROM history_month_imports \
                 AS h WHERE {}), 0) AS rows_inserted,",
                self.of_this_run_as("h")
            ),
            &format!(
                "    COALESCE((SELECT (h.report ->> 'days')::bigint FROM history_month_imports \
                 AS h WHERE {}), 0) AS days_with_rows,",
                self.of_this_run_as("h")
            ),
            &format!(
                "    (SELECT count(*) FROM {STAGING_PAIRS} WHERE left_out = 'history') \
                 AS pairs_of_a_history_import,",
            ),
            &format!(
                "    (SELECT count(*) FROM {STAGING_PAIRS} WHERE left_out = 'snapshot') \
                 AS pairs_of_a_daily_snapshot;",
            ),
        ])
    }

    /// The whole script, in the order `psql` runs it.
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = vec![self.preamble(), self.refuse_existing()];
        parts.append(&mut self.partition());
        parts.push(self.staging());
        parts.push(Part::Sql(format!("{}\n", copy::copy_head(STAGING_ROWS))));
        parts.push(Part::Rows);
        parts.push(self.files());
        parts.append(&mut self.pairs());
        parts.push(self.left_out_by_history());
        parts.push(self.left_out_by_snapshot());
        parts.append(&mut self.refuse_repeated());
        parts.push(self.insert());
        parts.push(self.say_nothing());
        parts.push(sql(&["COMMIT;"]));
        parts.push(sql(&[&format!("ANALYZE {};", partition(self.month))]));
        parts.push(self.report());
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

    /// Every part, with the rows in place of the body, so a reader can see the order.
    fn script(plan: &Plan) -> String {
        plan.parts()
            .iter()
            .map(|part| match part {
                Part::Sql(text) => text.clone(),
                Part::Rows => "<the month's rows>\n".to_string(),
            })
            .collect()
    }

    #[test]
    fn the_script_runs_the_month_in_the_order_the_import_needs() {
        let parts = texts(&plan("2024-02"));
        let rows = format!("CREATE TEMP TABLE {STAGING_ROWS}");
        let copy = format!("COPY {STAGING_ROWS}");
        let files = format!("CREATE TEMP TABLE {STAGING_FILES}");
        let pairs = format!("CREATE TEMP TABLE {STAGING_PAIRS}");
        let clash = format!("CREATE TEMP TABLE {STAGING_CLASH}");
        let wanted = [
            r"\set ON_ERROR_STOP on",
            "DO $tcgcsv_guard$",
            "CREATE TABLE IF NOT EXISTS historical_prices_2024_02",
            "CREATE INDEX IF NOT EXISTS historical_prices_2024_02_group_date",
            "CREATE INDEX IF NOT EXISTS historical_prices_2024_02_product_date",
            rows.as_str(),
            copy.as_str(),
            "<rows>",
            files.as_str(),
            &format!("DROP TABLE IF EXISTS pg_temp.{STAGING_PAIRS};")[..],
            pairs.as_str(),
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'history'")[..],
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'snapshot'")[..],
            clash.as_str(),
            "DO $tcgcsv_repeat$",
            "WITH inserted AS (",
            "DO $tcgcsv_nothing$",
            "COMMIT;",
            "ANALYZE historical_prices_2024_02;",
            "SELECT",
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
    fn the_script_opens_the_way_a_reader_of_sql_needs() {
        let opened = find(&plan("2024-02"), r"\set");
        assert!(opened.starts_with("\\set ON_ERROR_STOP on\n"), "{opened}");
        assert!(
            opened.contains("SET client_encoding = 'UTF8';\n"),
            "{opened}"
        );
        assert!(opened.contains("BEGIN;\n"), "{opened}");
        assert!(
            opened.contains("SET LOCAL lock_timeout = '15s';\n"),
            "{opened}"
        );
        // The lock timeout is inside the transaction and before any of its DDL.
        assert!(
            opened.find("BEGIN;").expect("the transaction")
                < opened.find("lock_timeout").expect("a wait for a lock")
        );
        let whole = script(&plan("2024-02"));
        assert!(
            whole.find("lock_timeout").expect("a wait for a lock")
                < whole
                    .find("CREATE TABLE IF NOT EXISTS")
                    .expect("the first DDL"),
            "the lock timeout comes after the DDL it is meant to bound"
        );
    }

    /// A line `psql` has to finish reading before the next one means what it says.
    #[test]
    fn every_part_outside_the_rows_is_a_statement_psql_can_end() {
        let parts = plan("2024-02").parts();
        let mut before = Option::<usize>::None;
        for (index, part) in parts.iter().enumerate() {
            let text = match part {
                Part::Sql(text) => text,
                Part::Rows => continue,
            };
            let lines = text
                .lines()
                .map(str::trim_end)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>();
            for line in &lines {
                if line.starts_with('\\') {
                    assert_eq!(
                        *line, r"\set ON_ERROR_STOP on",
                        "part {index} holds a meta-command inside a statement"
                    );
                    assert!(!line.ends_with(';'), "a meta-command ends with a semicolon");
                    continue;
                }
                assert!(
                    !line.starts_with(r"\N") && !line.starts_with("\\."),
                    "part {index} holds a row line where psql would read SQL: {line:?}"
                );
            }
            let last = lines.last().expect("a part with a line");
            assert!(
                last.ends_with(';'),
                "part {index} does not end as a statement: {last:?}"
            );
            if text.starts_with("COPY ") {
                before = Some(index);
            }
        }
        // The copy head is its own part, and it is the statement the rows follow.
        let head = before.expect("the COPY part");
        let Part::Sql(head_text) = &parts[head] else {
            panic!("the part that opens the rows is not SQL");
        };
        assert_eq!(head_text.trim_end(), copy::copy_head(STAGING_ROWS));
        assert_eq!(
            parts[head + 1],
            Part::Rows,
            "the rows follow something else"
        );
        assert!(copy::copy_head(STAGING_ROWS).ends_with(';'));
    }

    #[test]
    fn a_pair_the_daily_snapshots_hold_is_left_out() {
        let update = find(
            &plan("2024-02"),
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'snapshot'"),
        );
        for wanted in [
            "FROM snapshot_categories AS s",
            "substring(s.snapshot_timestamp, 1, 10)",
            "= to_char(p.observed_on, 'YYYY-MM-DD')",
            "AND s.category_id = p.category_id",
            "AND p.left_out IS NULL;",
        ] {
            assert!(update.contains(wanted), "{wanted} → {update}");
        }
        assert!(
            !update.contains("history_month_imports"),
            "the snapshot list reads the history table too: {update}"
        );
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
            "'daily_coverage', COALESCE((",
            "jsonb_object_agg(c.category_id::text, c.row_count) AS row_counts,",
            "jsonb_object_agg(c.category_id::text, c.group_count) AS group_counts",
            "ORDER BY d.day) FROM by_day AS d",
            "WHERE (SELECT count(*) FROM inserted) > 0;",
        ] {
            assert!(insert.contains(wanted), "{wanted} → {insert}");
        }
        assert!(!insert.contains("skipped_days"), "{insert}");
        assert!(!insert.contains("FROM historical_prices"), "{insert}");
        let notice = find(&plan("2024-02"), "DO $tcgcsv_nothing$");
        assert!(
            notice.contains("'month % of source %: no row"),
            "the notice names neither the month nor the source: {notice}"
        );
        assert!(
            notice.contains("'2024-02', 'tcgcsv-archive';"),
            "the notice's own two parameters: {notice}"
        );
        assert!(
            notice.contains("no row was inserted into historical_prices"),
            "{notice}"
        );
        assert!(
            notice.contains("IF NOT EXISTS (SELECT 1 FROM history_month_imports"),
            "{notice}"
        );
    }

    #[test]
    fn a_pair_the_table_already_holds_refuses_the_script() {
        let scan = find(
            &plan("2024-02"),
            &format!("CREATE TEMP TABLE {STAGING_CLASH}"),
        );
        for wanted in [
            "WHERE p.left_out IS NULL",
            "FROM historical_prices AS h",
            "h.observed_on >= DATE '2024-02-01' AND h.observed_on < DATE '2024-03-01'",
            "h.observed_on = p.observed_on",
            "h.category_id = p.category_id",
        ] {
            assert!(scan.contains(wanted), "{wanted} → {scan}");
        }
        let refused = find(&plan("2024-02"), "DO $tcgcsv_repeat$");
        for wanted in [
            "SELECT count(*) INTO how_many FROM tcgcsv_archive_clash;",
            "LIMIT 5) AS c;",
            "RAISE EXCEPTION 'historical_prices already holds rows for % (day, category) \
             pairs of month 2024-02, the first up to five are %",
            "how_many, the_first;",
        ] {
            assert!(refused.contains(wanted), "{wanted} → {refused}");
        }
        // The rows are only written by a statement that comes after the refusal.
        let order = script(&plan("2024-02"));
        assert!(
            order.find("$tcgcsv_repeat$;").expect("the refusal")
                < order
                    .find("INSERT INTO historical_prices")
                    .expect("the rows"),
            "the rows can be written before the refusal runs"
        );
    }

    #[test]
    fn a_covered_pair_of_any_source_is_left_out_of_the_month() {
        let marked = find(
            &plan("2024-02"),
            &format!("UPDATE {STAGING_PAIRS} AS p SET left_out = 'history'"),
        );
        for wanted in [
            "FROM history_month_imports AS h",
            "WHERE h.month = DATE '2024-02-01'",
            "jsonb_typeof(h.report -> 'daily_coverage') = 'array'",
            "covered.element ->> 'date' = to_char(p.observed_on, 'YYYY-MM-DD')",
            "jsonb_exists(covered.element -> 'rows', p.category_id::text)",
            "AND p.left_out IS NULL;",
        ] {
            assert!(marked.contains(wanted), "{wanted} → {marked}");
        }
        assert!(
            !marked.contains("DELETE FROM"),
            "a counted list must not delete its rows: {marked}"
        );
    }

    #[test]
    fn a_month_already_imported_from_this_source_refuses_the_script() {
        let guard = find(&plan("2024-02"), "DO $tcgcsv_guard$");
        for wanted in [
            "WHERE month = DATE '2024-02-01' AND source = 'tcgcsv-archive'",
            "RAISE EXCEPTION 'month 2024-02 is already imported",
        ] {
            assert!(guard.contains(wanted), "{wanted} → {guard}");
        }
    }

    #[test]
    fn the_last_statement_says_what_the_database_did() {
        let parts = texts(&plan("2024-02"));
        let told = parts.last().expect("a script that ends");
        assert!(told.starts_with("SELECT\n"), "{told}");
        for wanted in [
            "'2024-02' AS month,",
            "'tcgcsv-archive' AS source,",
            "(h.report ->> 'rows')::bigint",
            "(h.report ->> 'days')::bigint",
            "AS rows_inserted,",
            "AS days_with_rows,",
            "WHERE left_out = 'history') AS pairs_of_a_history_import,",
            "WHERE left_out = 'snapshot') AS pairs_of_a_daily_snapshot;",
        ] {
            assert!(told.contains(wanted), "{wanted} → {told}");
        }
        let whole = script(&plan("2024-02"));
        let told = whole
            .find("AS pairs_of_a_daily_snapshot;")
            .expect("the last statement");
        let committed = whole.find("COMMIT;").expect("a script that commits");
        let analysed = whole
            .find("ANALYZE historical_prices_2024_02;")
            .expect("the partition is looked at");
        assert!(
            committed < analysed && analysed < told,
            "the counts are not printed after the commit and the analyze: {whole}"
        );
    }

    #[test]
    fn december_is_partitioned_into_the_next_year() {
        let parts = texts(&plan("2024-12"));
        let create = find(
            &plan("2024-12"),
            "CREATE TABLE IF NOT EXISTS historical_prices_2024_12",
        );
        assert!(
            create.contains("PARTITION OF historical_prices"),
            "{create}"
        );
        assert!(
            create.contains("FOR VALUES FROM ('2024-12-01') TO ('2025-01-01')"),
            "{create}"
        );
        let guard = parts
            .iter()
            .find(|text| text.starts_with("DO $tcgcsv_guard$"))
            .expect("the month's own guard");
        assert!(guard.contains("WHERE month = DATE '2024-12-01'"), "{guard}");
        let scan = parts
            .iter()
            .find(|text| text.starts_with(&format!("CREATE TEMP TABLE {STAGING_CLASH}")))
            .expect("the duplicate scan");
        assert!(scan.contains("h.observed_on < DATE '2025-01-01'"), "{scan}");
        assert_eq!(
            parts
                .last()
                .expect("a script that ends")
                .lines()
                .next()
                .expect("a last statement"),
            "SELECT",
            "the script does not end with the counts it printed"
        );
        assert!(
            parts
                .iter()
                .any(|text| text.starts_with("ANALYZE historical_prices_2024_12;")),
            "the partition is not looked at: {parts:?}"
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
        let parts = texts(&one);
        let guard = &parts[1];
        assert!(guard.contains("'tcgcsv''-archive'"), "{guard}");
        let files = parts
            .iter()
            .find(|text| text.starts_with(&format!("CREATE TEMP TABLE {STAGING_FILES}")))
            .expect("the day list");
        assert!(
            files.contains("('2024-02-08', 'prices-''08''.7z', NULL)"),
            "{files}"
        );
        let insert = parts
            .iter()
            .find(|text| text.starts_with("WITH "))
            .expect("the insert");
        // Here the name is written out rather than compared, in the column the row is
        // keyed by: a quote that is not doubled would end the literal and let the rest of
        // the line mean SQL.
        let columns =
            "INSERT INTO history_month_imports (month, source, archive_signature, report)";
        assert!(insert.contains(columns), "{insert}");
        assert!(
            insert.contains("SELECT DATE '2024-02-01', 'tcgcsv''-archive',"),
            "{insert}"
        );
        let told = parts.last().expect("the script's end");
        assert!(told.contains("'tcgcsv''-archive' AS source,"), "{told}");
    }

    /// The column names one `name type` line list declares, in order.
    fn declared(statement: &str) -> Vec<String> {
        statement
            .lines()
            .skip(1)
            .map(str::trim)
            .take_while(|line| !line.starts_with(')'))
            .filter_map(|line| line.split_whitespace().next())
            .map(|word| word.trim_end_matches(',').to_string())
            .collect()
    }

    /// The columns the `COPY` names, in order.
    fn copied(statement: &str) -> Vec<String> {
        let (_, rest) = statement.split_once('(').expect("a column list");
        let (list, _) = rest.split_once(')').expect("a column list");
        list.split(", ").map(|name| name.to_string()).collect()
    }

    #[test]
    fn the_copy_names_every_column_and_no_more() {
        let plan = plan("2024-02");
        let staging = find(&plan, &format!("CREATE TEMP TABLE {STAGING_ROWS} ("));
        let columns = declared(&staging);
        assert_eq!(
            columns.len(),
            copy::FIELDS,
            "the staging table's own columns"
        );
        assert_eq!(
            copied(&find(&plan, "COPY ")),
            columns,
            "the copy and the staging table drift apart"
        );
    }
}
