//! The tool as the operator uses it: a command line in, a script or a report out.
//!
//! Every tree here is one the test wrote, and every tree a test reads is written under
//! `tree`, beside the work folder and the report the run itself makes — a run refuses
//! an input folder that holds anything that is not a day. No test needs the external
//! program: the one archive run there is the run that names a program which is not
//! there, which is the error the operator sees first when `7z` is not installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tcgcsv_archive::{parse, Command};

/// A folder the test made and removes again, also when the test panics.
struct Gone(PathBuf);

impl Gone {
    fn new(tag: &str) -> Gone {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "pokoin-tcgcsv-archive-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("tree")).expect("a temp folder the test can write");
        Gone(dir)
    }

    /// The folder of already unpacked days.
    fn tree(&self) -> PathBuf {
        self.0.join("tree")
    }

    /// The folder of dated archives.
    fn archives(&self) -> PathBuf {
        self.0.join("archives")
    }

    /// One `prices` file of one day: the tree TCGCSV's own dump has.
    fn prices(&self, day: &str, category: &str, group: &str, body: &str) {
        let dir = self.tree().join(day).join(category).join(group);
        fs::create_dir_all(&dir).expect("a group folder");
        fs::write(dir.join("prices"), body).expect("a prices file");
    }

    fn work(&self) -> PathBuf {
        self.0.join("work")
    }

    fn report(&self) -> PathBuf {
        self.0.join("report.json")
    }
}

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One `results` element of a `prices` file, from the fields the test names.
fn result(fields: &str) -> String {
    format!(r#"{{"success": true, "errors": [], "results": [{{{fields}}}]}}"#)
}

fn argv(command: &str, input: &str, dir: &Path, work: &Path, extra: &[&str]) -> Vec<String> {
    let mut words = vec![
        command.to_string(),
        input.to_string(),
        dir.display().to_string(),
        "--work".to_string(),
        work.display().to_string(),
    ];
    words.extend(extra.iter().map(|word| word.to_string()));
    words
}

/// A whole `sql` command line over a folder that need not exist, with the flags given.
fn sql_line(extra: &[&str]) -> Vec<String> {
    let mut words = vec![
        "sql".to_string(),
        "--unpacked".to_string(),
        "/in".to_string(),
        "--month".to_string(),
        "2024-02".to_string(),
        "--work".to_string(),
        "/w".to_string(),
    ];
    words.extend(extra.iter().map(|word| word.to_string()));
    words
}

/// The days a run is given, as the flags that say so.
fn days(from: &str, to: &str) -> Vec<String> {
    vec![
        "--from".to_string(),
        from.to_string(),
        "--to".to_string(),
        to.to_string(),
    ]
}

/// The script one `sql` run writes for a tree the test wrote between two days.
fn sql_of(root: &Gone, month: &str, from: &str, to: &str, extra: &[&str]) -> String {
    let mut words = days(from, to);
    words.push("--month".to_string());
    words.push(month.to_string());
    let extra = words
        .iter()
        .map(String::as_str)
        .chain(extra.iter().copied());
    let argv = argv(
        "sql",
        "--unpacked",
        &root.tree(),
        &root.work(),
        &extra.collect::<Vec<_>>(),
    );
    let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
        panic!("asked for sql");
    };
    let mut out = Vec::new();
    tcgcsv_archive::sql(&args, &mut out).expect("a script for a month that is there");
    String::from_utf8(out).expect("a script of text")
}

/// The error one `sql` run answers with, and nothing on standard output.
fn refused(root: &Gone, month: &str, from: &str, to: &str, extra: &[&str]) -> String {
    let mut words = days(from, to);
    words.push("--month".to_string());
    words.push(month.to_string());
    let words = words
        .iter()
        .map(String::as_str)
        .chain(extra.iter().copied())
        .collect::<Vec<_>>();
    let argv = argv("sql", "--unpacked", &root.tree(), &root.work(), &words);
    let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
        panic!("asked for sql");
    };
    let mut out = Vec::new();
    let error = tcgcsv_archive::sql(&args, &mut out).expect_err("a run that was asked to fail");
    assert!(out.is_empty(), "a script was written after all");
    error
}

#[test]
fn a_month_becomes_one_transaction_of_its_own_rows() {
    let root = Gone::new("import-month");
    root.prices(
        "2024-02-08",
        "3",
        "100",
        &result(
            r#""productId": 190087, "lowPrice": 14.64, "midPrice": 3, "highPrice": 0.01,
               "marketPrice": null, "subTypeName": "Normal""#,
        ),
    );
    root.prices(
        "2024-02-08",
        "85",
        "7",
        &result(r#""productId": 4, "subTypeName": "Reverse Holofoil""#),
    );
    root.prices(
        "2024-02-09",
        "3",
        "100",
        &result(r#""productId": 5, "lowPrice": 0, "subTypeName": "X""#),
    );
    let script = sql_of(&root, "2024-02", "2024-02-08", "2024-02-09", &[]);
    let body = script
        .split("FROM STDIN;\n")
        .nth(1)
        .expect("the rows after the copy head")
        .split("\\.\n")
        .next()
        .expect("the body before its end")
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| line.split('\t').take(5).collect::<Vec<_>>().join("|"))
        .collect::<Vec<_>>();
    assert_eq!(
        body,
        vec![
            "2024-02-08|3|100|190087|Normal",
            "2024-02-08|85|7|4|Reverse Holofoil",
            "2024-02-09|3|100|5|X",
        ]
    );
    assert!(
        script.contains("190087\tNormal\t14.64\t3\t0.01\t\\N\t\\N"),
        "{script}"
    );
    assert!(script.contains("4\tReverse Holofoil\t\\N\t\\N\t\\N\t\\N\t\\N"));
    assert!(script.starts_with(r"\set ON_ERROR_STOP on"), "{script}");
    assert!(script.contains("SET LOCAL lock_timeout = '15s';\n"));
    assert!(script.contains("BEGIN;\n"));
    assert!(script.contains("\nCOMMIT;\n"));
    assert!(
        script.ends_with("AS pairs_of_a_daily_snapshot;\n"),
        "{script}"
    );
    assert!(script.contains("ANALYZE historical_prices_2024_02;"));
    assert!(!script.contains("pokoin"), "the script names nobody's run");
}

#[test]
fn a_subtype_that_holds_a_tab_and_a_backslash_survives_the_copy() {
    let root = Gone::new("import-escape");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "a\tb\\c\"d""#),
    );
    let script = sql_of(&root, "2024-02", "2024-02-08", "2024-02-08", &[]);
    let line = script
        .lines()
        .find(|line| line.starts_with("2024-02-08\t3\t1\t1\t"))
        .expect("the row");
    let fields = line.split('\t').collect::<Vec<_>>();
    assert_eq!(fields[4], format!(r"a\tb\\c{}d", '"'), "{line}");
    assert_eq!(fields.len(), 10, "{line}");
}

#[test]
fn the_month_boundary_of_the_partition_is_the_next_years_first_day() {
    let root = Gone::new("import-december");
    root.prices(
        "2024-12-31",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    let script = sql_of(&root, "2024-12", "2024-12-31", "2024-12-31", &[]);
    assert!(
        script.contains("CREATE TABLE IF NOT EXISTS historical_prices_2024_12"),
        "{script}"
    );
    assert!(
        script.contains("FOR VALUES FROM ('2024-12-01') TO ('2025-01-01');"),
        "{script}"
    );
    assert!(
        script.contains("h.observed_on < DATE '2025-01-01'"),
        "a row of the next year would be refused: {script}"
    );
    assert!(script.contains("ANALYZE historical_prices_2024_12;"));
}

#[test]
fn a_source_of_its_own_names_the_row_it_imports() {
    let root = Gone::new("import-source");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    let script = sql_of(
        &root,
        "2024-02",
        "2024-02-08",
        "2024-02-08",
        &["--source", "other-run"],
    );
    assert!(
        script.contains("WHERE month = DATE '2024-02-01' AND source = 'other-run'"),
        "{script}"
    );
    assert!(script.contains("'other-run', '"), "{script}");
    assert!(script.contains("'other-run' AS source,"), "{script}");
    assert!(
        !script.contains("tcgcsv-archive'"),
        "the default source crept in: {script}"
    );
}

#[test]
fn a_source_that_could_be_sql_is_refused_before_anything_is_read() {
    for given in ["tcgcsv'-archive", "TCGCSV", "a b", "a/b", "a;b"] {
        let error = parse(sql_line(&["--source", given])).expect_err("a source that is not a name");
        assert!(error.contains("--source must be"), "{given} → {error}");
    }
    let long = "a".repeat(41);
    let error = parse(sql_line(&["--source", long.as_str()])).expect_err("a name too long");
    assert!(error.contains("--source must be"), "{error}");
    // A name of the shape that is asked for is taken, even one a reader would not like.
    // Written inline, because a value that starts with a dash is the flag's own absence.
    let parsed = parse(sql_line(&["--source=-a-0"])).expect("a source of a-z, 0-9 and -");
    let Command::Sql(args) = parsed else {
        panic!("asked for sql");
    };
    assert_eq!(args.source, "-a-0");
}

#[test]
fn every_refusal_names_the_file_it_came_from_and_writes_no_script() {
    let cases: Vec<(String, &str)> = vec![
        (String::from("{"), "is not valid JSON"),
        (
            String::from(r#"{"success": false, "results": []}"#),
            "success is not true",
        ),
        (
            String::from(r#"{"success": true}"#),
            "results is not an array",
        ),
        (
            result(r#""productId": "1", "subTypeName": "X""#),
            "no integer productId",
        ),
        (result(r#""productId": 1"#), "no subTypeName to store"),
        (
            result(r#""productId": 1, "subTypeName": "X", "lowPrice": "1""#),
            "neither a number nor null",
        ),
        (
            result(r#""productId": 1, "subTypeName": "X", "midPrice": 18446744073709551616"#),
            "cannot write as the number the file stated",
        ),
    ];
    for (body, wanted) in cases {
        let root = Gone::new("import-refused");
        root.prices("2024-02-08", "3", "1", &body);
        let error = refused(&root, "2024-02", "2024-02-08", "2024-02-08", &[]);
        assert!(error.contains("2024-02-08/3/1/prices"), "{body} → {error}");
        assert!(error.contains(wanted), "{body} → {error}");
        let left = fs::read_dir(root.work()).expect("the work dir").count();
        assert_eq!(left, 0, "the run left its folder behind");
    }
}

#[test]
fn a_name_that_is_not_a_day_refuses_the_run_through_the_command_line() {
    let root = Gone::new("import-stray-day");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    fs::create_dir_all(root.tree().join("2024-02-08").join("three"))
        .expect("a folder that is not a category");
    let error = refused(&root, "2024-02", "2024-02-08", "2024-02-08", &[]);
    assert!(error.contains("2024-02-08/three"), "{error}");
    assert!(error.contains("not an integer id"), "{error}");

    let root = Gone::new("import-stray-root");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    fs::write(root.tree().join("latest"), b"x").expect("a stray file beside the days");
    let error = refused(&root, "2024-02", "2024-02-08", "2024-02-08", &[]);
    assert!(error.contains("latest"), "{error}");
    assert!(error.contains("not a YYYY-MM-DD day folder"), "{error}");
}

#[test]
fn a_day_of_the_span_that_is_not_there_refuses_the_run_through_the_command_line() {
    let root = Gone::new("import-gap");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    root.prices(
        "2024-02-10",
        "3",
        "1",
        &result(r#""productId": 2, "subTypeName": "X""#),
    );
    let error = refused(&root, "2024-02", "2024-02-08", "2024-02-10", &[]);
    assert!(error.contains("has none of the 1 day"), "{error}");
    assert!(error.contains("2024-02-09"), "{error}");
}

#[test]
fn a_program_that_says_nothing_about_the_archive_leaves_the_day_refused() {
    let root = Gone::new("import-quiet");
    let archives = root.archives();
    fs::create_dir_all(&archives).expect("the archive folder");
    fs::write(
        archives.join("prices-2024-02-08.ppmd.7z"),
        b"not a 7z file at all",
    )
    .expect("a stand-in archive");
    let extra = days("2024-02-08", "2024-02-08");
    let mut words = extra.iter().map(String::as_str).collect::<Vec<_>>();
    words.push("--month");
    words.push("2024-02");
    words.push("--seven-zip");
    words.push("/bin/true");
    let argv = argv("sql", "--archives", &archives, &root.work(), &words);
    let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
        panic!("asked for sql");
    };
    let mut out = Vec::new();
    let error = tcgcsv_archive::sql(&args, &mut out).expect_err("a program that lists nothing");
    assert!(error.contains("names no file"), "{error}");
    assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
    assert!(out.is_empty(), "a script was written after all");
    let left = fs::read_dir(root.work()).expect("the work dir").count();
    assert_eq!(left, 0, "the run left its folder behind");
}

#[test]
fn inspect_lists_the_days_it_found_and_the_days_it_did_not() {
    let root = Gone::new("import-inspect");
    let report = root.report();
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    root.prices(
        "2024-02-08",
        "3",
        "2",
        r#"{"success": true, "errors": [], "results": []}"#,
    );
    root.prices("2024-02-10", "3", "1", "{");
    let Command::Inspect(args) = parse(argv(
        "inspect",
        "--unpacked",
        &root.tree(),
        &root.work(),
        &[
            "--report",
            &report.display().to_string(),
            "--from",
            "2024-02-08",
            "--to",
            "2024-02-10",
        ],
    ))
    .expect("a complete inspect run") else {
        panic!("asked for inspect");
    };
    let summary = tcgcsv_archive::inspect(&args).expect("a report of three days");
    assert_eq!(
        (
            summary.days,
            summary.present,
            summary.missing,
            summary.failed
        ),
        (3, 1, 1, 1)
    );
    let text = fs::read_to_string(&report).expect("the report");
    let read: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(read["from"], "2024-02-08");
    assert_eq!(read["days"][0]["rows"]["3"], 1);
    assert_eq!(read["days"][0]["groups"]["3"], 2);
    assert_eq!(read["days"][0]["prices_files"], 2);
    assert_eq!(read["days"][1]["missing"], true);
    assert!(read["days"][2]["error"]
        .as_str()
        .expect("an error")
        .contains("is not valid JSON"));
    assert_eq!(read["totals"]["missing"], 1);
    assert_eq!(read["totals"]["failed"], 1);
    let again = tcgcsv_archive::inspect(&args).expect("the same days read again");
    assert_eq!(again, summary, "a second run counts differently");
    assert_eq!(
        fs::read_to_string(&report).expect("the report again"),
        text,
        "a second run over the same files writes other bytes"
    );
}

#[test]
fn an_archive_of_a_program_that_is_not_there_names_both() {
    let root = Gone::new("import-program");
    let archives = root.archives();
    fs::create_dir_all(&archives).expect("the archive folder");
    fs::write(
        archives.join("prices-2024-02-08.ppmd.7z"),
        b"not a 7z file at all",
    )
    .expect("a stand-in archive");
    let report = root.report();
    let Command::Inspect(args) = parse(argv(
        "inspect",
        "--archives",
        &archives,
        &root.work(),
        &[
            "--report",
            &report.display().to_string(),
            "--seven-zip",
            "/nonexistent/7z",
        ],
    ))
    .expect("a complete inspect run") else {
        panic!("asked for inspect");
    };
    let summary = tcgcsv_archive::inspect(&args).expect("a report of a day that failed");
    assert_eq!((summary.days, summary.present, summary.failed), (1, 0, 1));
    let text = fs::read_to_string(&report).expect("the report");
    assert!(text.contains("cannot start the external program"), "{text}");
    assert!(text.contains("/nonexistent/7z"), "{text}");
    assert!(text.contains("prices-2024-02-08.ppmd.7z"), "{text}");
    assert_eq!(
        tcgcsv_archive::dispatch(Command::Inspect(args.clone())).expect("a run"),
        1,
        "a refused day ends the run well"
    );
    let left = fs::read_dir(root.work()).expect("the work dir").count();
    assert_eq!(left, 0, "the run left its folder behind");
}

#[test]
fn the_work_folder_of_a_finished_run_holds_nothing_of_it() {
    let root = Gone::new("import-work");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    let script = sql_of(&root, "2024-02", "2024-02-08", "2024-02-08", &[]);
    assert!(script.contains("COMMIT;"), "{script}");
    let left = fs::read_dir(root.work())
        .expect("the work dir the run was given")
        .count();
    assert_eq!(left, 0, "the run left its own folder and rows behind");
}

#[test]
fn a_year_the_tool_will_not_do_arithmetic_for_is_refused() {
    for month in ["1999-12", "2101-01"] {
        let error = parse(vec![
            "sql".to_string(),
            "--unpacked".to_string(),
            "/in".to_string(),
            "--month".to_string(),
            month.to_string(),
            "--work".to_string(),
            "/w".to_string(),
        ])
        .expect_err("a month out of the years the run answers for");
        assert!(error.contains("between 2000 and 2100"), "{month} → {error}");
    }
    let error = parse(vec![
        "sql".to_string(),
        "--unpacked".to_string(),
        "/in".to_string(),
        "--month".to_string(),
        "2024-02".to_string(),
        "--work".to_string(),
        "/w".to_string(),
        "--from".to_string(),
        "1999-02-08".to_string(),
    ])
    .expect_err("a day out of the years the run answers for");
    assert!(error.contains("between 2000 and 2100"), "{error}");
}

#[test]
fn a_command_line_that_is_not_one_is_the_usage() {
    for argv in [
        vec!["sql".to_string()],
        vec!["nope".to_string()],
        vec![
            "sql".to_string(),
            "--archives".to_string(),
            "/a".to_string(),
        ],
        vec![
            "sql".to_string(),
            "--unpacked".to_string(),
            "/in".to_string(),
            "--month".to_string(),
            "2024-02".to_string(),
            "--work".to_string(),
            "/w".to_string(),
            "--from".to_string(),
            "2024-03-01".to_string(),
        ],
    ] {
        let error = parse(argv).expect_err("an incomplete command line");
        assert!(error.contains("usage:"), "{error}");
    }
}
