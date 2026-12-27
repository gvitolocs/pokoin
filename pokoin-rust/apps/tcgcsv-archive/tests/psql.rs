//! The one test that hands a generated script to a database that is real.
//!
//! `POKOIN_TCGCSV_TEST_PSQL` holds a command line, split at its spaces, that reads a SQL
//! script on its standard input and runs it in a scratch PostgreSQL: for example
//! `psql -X -q -d tcgprices_scratch`. Every script here begins by dropping and making the
//! tables it needs, so a database another run left behind is as good as an empty one, and
//! a wrapper that builds a fresh cluster per invocation works too. Unset, the test says so
//! and passes — nothing in this crate connects anywhere on its own. What it made is dropped
//! again on the way out, also when an assertion fails, so the scratch database is not left
//! holding a month nobody imported.
//!
//! What the four runs answer for is the half that no test of text can settle: that `psql`
//! enters copy mode at the `COPY` head, that a month written twice is refused by the script
//! itself rather than duplicated into a table that has no unique constraint, that the report
//! row counts only the rows that went in, and that a month whose every pair was left out
//! commits and says so without recording an import.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// The tool, run as the operator runs it.
const BIN: &str = env!("CARGO_BIN_EXE_pokoin-tcgcsv-archive");

/// The flag that asks for a real database.
const ASKED: &str = "POKOIN_TCGCSV_TEST_PSQL";

/// The tables the script is written for, as they are live: the price table partitioned by
/// day with no unique key of any kind, the import row, and the daily snapshots' list.
const SCHEMA: &str = "
DROP TABLE IF EXISTS historical_prices_2001_01;
DROP TABLE IF EXISTS historical_prices CASCADE;
DROP TABLE IF EXISTS history_month_imports CASCADE;
DROP TABLE IF EXISTS snapshot_categories CASCADE;
CREATE TABLE historical_prices (
    observed_on date NOT NULL,
    category_id integer NOT NULL,
    group_id integer NOT NULL,
    product_id bigint NOT NULL,
    subtype text NOT NULL,
    low_price numeric,
    mid_price numeric,
    high_price numeric,
    market_price numeric,
    direct_low_price numeric
) PARTITION BY RANGE (observed_on);
CREATE TABLE history_month_imports (
    month date NOT NULL,
    source text NOT NULL,
    archive_signature text NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT now(),
    report jsonb NOT NULL,
    PRIMARY KEY (month, source)
);
CREATE TABLE snapshot_categories (
    snapshot_timestamp text NOT NULL,
    category_id integer NOT NULL,
    metadata jsonb
);
";

/// The four tables above, dropped again. Every script here opens by dropping and making
/// them, so a database another run left behind is as good as an empty one; this is for the
/// other half, that a run does not leave its scratch database holding a month nobody
/// imported. It is reached through a guard, so a failed assertion drops it too.
const CLEANED: &str = "
DROP TABLE IF EXISTS historical_prices_2001_01;
DROP TABLE IF EXISTS historical_prices CASCADE;
DROP TABLE IF EXISTS history_month_imports CASCADE;
DROP TABLE IF EXISTS snapshot_categories CASCADE;
";

/// The day and category an earlier history import of another source claims, and the pair a
/// daily snapshot holds: one of each of the month's four pairs.
const HELD: &str = "
INSERT INTO history_month_imports (month, source, archive_signature, report)
    VALUES (DATE '2001-01-01', 'pokefolio-data', 'a',
        '{\"daily_coverage\": [{\"date\": \"2001-01-02\", \"rows\": {\"3\": 5}}]}'::jsonb);
INSERT INTO snapshot_categories (snapshot_timestamp, category_id)
    VALUES ('2001-01-03T05:00:00+0000', 4);
";

/// The month's own import row, which is what a finished run leaves behind and what a second
/// run of the same script has to notice.
const IMPORTED: &str = "
INSERT INTO history_month_imports (month, source, archive_signature, report)
    VALUES (DATE '2001-01-01', 'tcgcsv-archive', 'a',
        '{\"month\": \"2001-01\", \"days\": 2, \"rows\": 2}'::jsonb);
";

/// A month that is imported whole, but whose rows are already in the price table with no
/// import row to say so: the state a deleted report row leaves behind.
const UNRECORDED: &str = "
CREATE TABLE historical_prices_2001_01 PARTITION OF historical_prices
    FOR VALUES FROM ('2001-01-01') TO ('2001-02-01');
INSERT INTO historical_prices (observed_on, category_id, group_id, product_id, subtype)
    VALUES (DATE '2001-01-03', 5, 1, 99, 'Normal');
";

/// Every pair the month holds is somebody else's by now: two by an earlier history import
/// of a second source, one by the daily snapshot above.
const OTHER_PAIRS: &str = "
INSERT INTO history_month_imports (month, source, archive_signature, report)
    VALUES (DATE '2001-01-01', 'other-history', 'a',
        '{\"daily_coverage\": [{\"date\": \"2001-01-02\", \"rows\": {\"6\": 2}},
                              {\"date\": \"2001-01-03\", \"rows\": {\"5\": 3}}]}'::jsonb);
";

/// What the database ended up holding, one `name=value` line apiece. The script's own last
/// statement says the same things; these are read back out of the tables so the two cannot
/// agree by both being wrong.
const CHECKS: &str = "
SELECT 'rows=' || (SELECT count(*)::text FROM historical_prices)
    || ' days=' || (SELECT count(DISTINCT observed_on)::text FROM historical_prices);
SELECT 'pairs=' || COALESCE((SELECT string_agg(
        to_char(observed_on, 'YYYY-MM-DD') || '/c' || category_id::text
            || '/g' || group_id::text || '/p' || product_id::text, ','
        ORDER BY observed_on, category_id, group_id, product_id)
    FROM historical_prices), 'none');
SELECT 'stored=' || COALESCE((SELECT report ->> 'rows' FROM history_month_imports
    WHERE month = DATE '2001-01-01' AND source = 'tcgcsv-archive'), 'none');
SELECT 'cover=' || COALESCE((SELECT string_agg(el ->> 'date' || ':' || b.key || '=' || b.value,
        ',' ORDER BY el ->> 'date', b.key)
    FROM history_month_imports AS h,
        jsonb_array_elements(h.report -> 'daily_coverage') AS el,
        jsonb_each_text(el -> 'rows') AS b(key, value)
    WHERE h.source = 'tcgcsv-archive'), 'none');
SELECT 'left=' || COALESCE((SELECT string_agg(left_out, ','
        ORDER BY observed_on, category_id)
    FROM tcgcsv_archive_pairs WHERE left_out IS NOT NULL), 'none');
SELECT 'kept=' || (SELECT count(*)::text FROM tcgcsv_archive_pairs
    WHERE left_out IS NULL);
SELECT 'forms=' || (SELECT count(*)::text FROM historical_prices
    WHERE low_price = 3 AND mid_price = 0 AND high_price = 0.0000001
        AND market_price = -12.5 AND direct_low_price IS NULL);
SELECT 'escaped=' || (SELECT count(*)::text FROM historical_prices
    WHERE subtype = 'a' || chr(9) || 'b' || chr(92) || 'c');
";

/// A folder the test made and removes again, also when the test panics.
struct Gone(PathBuf);

impl Gone {
    fn new() -> Gone {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "pokoin-tcgcsv-archive-psql-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("tree")).expect("a temp folder the test can write");
        Gone(dir)
    }

    /// One `prices` file of one day, holding the given `results` element.
    fn prices(&self, day: &str, category: &str, group: &str, body: &str) {
        let dir = self.0.join("tree").join(day).join(category).join(group);
        fs::create_dir_all(&dir).expect("a group folder");
        fs::write(dir.join("prices"), body).expect("a prices file");
    }

    fn tree(&self) -> PathBuf {
        self.0.join("tree")
    }

    fn work(&self) -> PathBuf {
        self.0.join("work")
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The command line a scratch database is reached through, or nothing when the test was
/// not asked to run one.
fn scratch() -> Option<Vec<String>> {
    let given = std::env::var(ASKED).unwrap_or_default();
    let words = given
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!words.is_empty()).then_some(words)
}

/// One script, run: its exit status and both of its texts.
fn ask(words: &[String], script: &str) -> (i32, String, String) {
    let mut child = Command::new(&words[0])
        .args(&words[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| {
            panic!(
                "{ASKED} names {} which cannot be started: {error}",
                words[0]
            )
        });
    child
        .stdin
        .as_mut()
        .expect("a script to be read from")
        .write_all(script.as_bytes())
        .expect("the script reaches the database");
    let out = child.wait_with_output().expect("a run that ends");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The scratch database's tables, dropped again when the test lets go of this. A guard is
/// the only way to be dropped on the way out of a failed assertion, which is exactly when a
/// database is otherwise left holding the month.
///
/// Nothing in it may panic: this runs while the process is already unwinding, and a panic
/// there ends the test as an abort instead of as a failure that says what was expected. So
/// a program that cannot be started is simply a database that keeps its tables, which the
/// next run's own `DROP TABLE IF EXISTS` lines answer for.
struct Ended(Vec<String>);

impl Drop for Ended {
    fn drop(&mut self) {
        let started = Command::new(&self.0[0])
            .args(&self.0[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = started else {
            return;
        };
        if let Some(mut script) = child.stdin.take() {
            let _ = script.write_all(CLEANED.as_bytes());
        }
        let _ = child.wait();
    }
}

/// The script one `sql` run writes for the month the test wrote into `tree`.
fn script(root: &Gone) -> String {
    let out = Command::new(BIN)
        .args([
            "sql",
            "--unpacked",
            &root.tree().display().to_string(),
            "--month",
            "2001-01",
            "--from",
            "2001-01-02",
            "--to",
            "2001-01-03",
            "--work",
            &root.work().display().to_string(),
        ])
        .output()
        .expect("the tool can be started");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The rows the tool read, which is more than the database is given: two of the four
    // pairs are somebody else's already.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("4 rows read"),
        "the run did not say what it read: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("a script of text")
}

/// The content of one `prices` file: a `results` array of the one element `fields` builds.
fn file(fields: &str) -> String {
    format!(r#"{{"success": true, "errors": [], "results": [{{{fields}}}]}}"#)
}

/// The month's four pairs, two of which somebody else holds already. The rows that are not
/// carry the things the text format could lose: one line states an integer-valued decimal,
/// a negative zero, an exponent, a negative price and no `directLowPrice` at all, and the
/// other a subtype whose tab and backslash have to arrive as the two characters they are.
fn month(root: &Gone) {
    let held = file(r#""productId": 10, "lowPrice": 14.64, "subTypeName": "Normal""#);
    let forms = file(
        r#""productId": 11, "lowPrice": 3.0, "midPrice": -0.0, "highPrice": 1e-7,
           "marketPrice": -12.5, "subTypeName": "Normal""#,
    );
    let snapped = file(r#""productId": 12, "lowPrice": 1, "subTypeName": "Reverse Holofoil""#);
    let plain = file(r#""productId": 13, "lowPrice": 0.01, "subTypeName": "a\tb\\c""#);
    root.prices("2001-01-02", "3", "1", &held);
    root.prices("2001-01-02", "6", "1", &forms);
    root.prices("2001-01-03", "4", "1", &snapped);
    root.prices("2001-01-03", "5", "1", &plain);
}

/// Every run of the month, each against its own state of the same few tables.
#[test]
fn a_generated_script_runs_in_a_real_database() {
    let Some(words) = scratch() else {
        eprintln!("{ASKED} is not set: no script was handed to a database");
        return;
    };
    // Asked for first so that it is given up last, whatever the test did in between.
    let _ended = Ended(words.clone());
    let root = Gone::new();
    month(&root);
    let script = script(&root);
    assert!(script.contains(r"\set ON_ERROR_STOP on"), "{script}");

    // 1. The month goes in whole, and only the pairs nobody holds.
    let (code, out, error) = ask(&words, &format!("{SCHEMA}{HELD}{script}{CHECKS}"));
    assert_eq!(code, 0, "{error}\n{out}");
    for wanted in [
        "rows=2 days=2",
        "pairs=2001-01-02/c6/g1/p11,2001-01-03/c5/g1/p13",
        "stored=2",
        "cover=2001-01-02:6=1,2001-01-03:5=1",
        "left=history,snapshot",
        "kept=2",
        // The number forms and the escaped subtype, as the file wrote them.
        "forms=1",
        "escaped=1",
    ] {
        assert!(
            out.contains(wanted),
            "{wanted} is not in the database's answer: {out}"
        );
    }
    assert!(
        out.contains("pairs_of_a_history_import"),
        "the script's own last statement is missing: {out}"
    );
    assert!(
        !out.contains("2001-01-02/c3") && !out.contains("2001-01-03/c4"),
        "a pair somebody else holds was imported after all: {out}"
    );

    // 2. The same month again, with the row a finished run leaves behind, is refused before
    //    it can add a second copy of anything.
    let (code, out, error) = ask(&words, &format!("{SCHEMA}{HELD}{IMPORTED}{script}"));
    assert_ne!(
        code, 0,
        "a month that was already imported went through: {out}"
    );
    assert!(error.contains("is already imported"), "{error}");

    // 3. The same month with its report row deleted is refused too: the rows themselves
    //    are what counts, and the table cannot refuse a duplicate.
    let (code, out, error) = ask(&words, &format!("{SCHEMA}{HELD}{UNRECORDED}{script}"));
    assert_ne!(code, 0, "a month already in the table went in again: {out}");
    assert!(error.contains("already holds rows for"), "{error}");

    // 4. A month whose every pair is held elsewhere commits, records nothing, and says so.
    let (code, out, error) = ask(
        &words,
        &format!("{SCHEMA}{HELD}{OTHER_PAIRS}{script}{CHECKS}"),
    );
    assert_eq!(
        code, 0,
        "a month of nothing was not committed: {error}\n{out}"
    );
    assert!(
        error.contains("no row was inserted into historical_prices"),
        "the empty month went unremarked: {error}"
    );
    for wanted in [
        "rows=0 days=0",
        "stored=none",
        "cover=none",
        "kept=0",
        "forms=0",
    ] {
        assert!(
            out.contains(wanted),
            "{wanted} is not in the database's answer: {out}"
        );
    }
    // The pairs in their own (date, category) order: three of them an earlier import covers,
    // the fourth a daily snapshot holds.
    assert!(
        out.contains("left=history,history,snapshot,history"),
        "the reasons were not each recorded: {out}"
    );
    let left = fs::read_dir(root.work())
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(left, 0, "the tool left its folder behind");
}
