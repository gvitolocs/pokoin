//! The tool as the operator uses it: a command line in, a script or a report out.
//!
//! Every tree here is one the test wrote, and every one of them is read through
//! `--unpacked`, so no run needs the external program. The archive run that does name
//! a program that is not there, which is the error the operator sees first when `7z`
//! is not installed.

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
        fs::create_dir_all(&dir).expect("a temp folder the test can write");
        Gone(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// One `prices` file of one day: the tree TCGCSV's own dump has.
    fn prices(&self, day: &str, category: &str, group: &str, body: &str) {
        let dir = self.path().join(day).join(category).join(group);
        fs::create_dir_all(&dir).expect("a group folder");
        fs::write(dir.join("prices"), body).expect("a prices file");
    }

    fn work(&self) -> PathBuf {
        self.path().join("work")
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

fn sql_of(root: &Path, month: &str, extra: &[&str]) -> String {
    let mut argv = vec![
        "sql".to_string(),
        "--unpacked".to_string(),
        root.display().to_string(),
        "--month".to_string(),
        month.to_string(),
        "--work".to_string(),
        root.join("work").display().to_string(),
    ];
    argv.extend(extra.iter().map(|word| word.to_string()));
    let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
        panic!("asked for sql");
    };
    let mut out = Vec::new();
    tcgcsv_archive::sql(&args, &mut out).expect("a script for a month that is there");
    String::from_utf8(out).expect("a script of text")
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
    let script = sql_of(root.path(), "2024-02", &[]);
    let body = script
        .split("FROM STDIN\n")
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
    assert!(script.contains("BEGIN;\n"));
    assert!(script.contains("\nCOMMIT;\n"));
    assert!(script.ends_with("ANALYZE historical_prices_2024_02;\n"));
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
    let script = sql_of(root.path(), "2024-02", &[]);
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
    let script = sql_of(root.path(), "2024-12", &[]);
    assert!(
        script.contains("CREATE TABLE IF NOT EXISTS historical_prices_2024_12"),
        "{script}"
    );
    assert!(
        script.contains("FOR VALUES FROM ('2024-12-01') TO ('2025-01-01');"),
        "{script}"
    );
    assert!(script.contains("ANALYZE historical_prices_2024_12;"));
}

#[test]
fn a_skip_file_keeps_a_day_out_of_the_script_and_into_the_report() {
    let root = Gone::new("import-skip");
    let skipped = root.path().join("skip.txt");
    fs::write(&skipped, "2024-02-08\n").expect("a skip file");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    root.prices(
        "2024-02-09",
        "3",
        "2",
        &result(r#""productId": 2, "subTypeName": "X""#),
    );
    let script = sql_of(
        root.path(),
        "2024-02",
        &["--skip-days", &skipped.display().to_string()],
    );
    assert!(!script.contains("2024-02-08\t3\t1"), "{script}");
    assert!(script.contains("2024-02-09\t3\t2\t2\tX"), "{script}");
    assert!(script.contains("('2024-02-08')"), "{script}");
    assert!(script.contains("'skipped_days', COALESCE"));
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
    let script = sql_of(root.path(), "2024-02", &["--source", "tcgcsv'-archive"]);
    assert!(
        script.contains("WHERE month = DATE '2024-02-01' AND source = 'tcgcsv''-archive'"),
        "{script}"
    );
    assert!(script.contains("'tcgcsv''-archive', '"), "{script}");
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
    ];
    for (body, wanted) in cases {
        let root = Gone::new("import-refused");
        root.prices("2024-02-08", "3", "1", &body);
        let argv = vec![
            "sql".to_string(),
            "--unpacked".to_string(),
            root.path().display().to_string(),
            "--month".to_string(),
            "2024-02".to_string(),
            "--work".to_string(),
            root.work().display().to_string(),
        ];
        let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
            panic!("asked for sql");
        };
        let mut out = Vec::new();
        let error =
            tcgcsv_archive::sql(&args, &mut out).expect_err("a prices file that is not a row");
        assert!(error.contains("2024-02-08/3/1/prices"), "{body} → {error}");
        assert!(error.contains(wanted), "{body} → {error}");
        assert!(out.is_empty(), "{body} → a script was written");
        let left = fs::read_dir(root.work()).expect("the work dir").count();
        assert_eq!(left, 0, "the run left its folder behind");
    }
}

#[test]
fn a_day_folder_that_is_not_the_archives_own_day_is_refused() {
    let root = Gone::new("import-stray");
    root.prices(
        "2024-02-08",
        "3",
        "1",
        &result(r#""productId": 1, "subTypeName": "X""#),
    );
    fs::create_dir_all(root.path().join("2024-02-08").join("three"))
        .expect("a folder that is not a category");
    let argv = vec![
        "sql".to_string(),
        "--unpacked".to_string(),
        root.path().display().to_string(),
        "--month".to_string(),
        "2024-02".to_string(),
        "--work".to_string(),
        root.work().display().to_string(),
    ];
    let Command::Sql(args) = parse(argv).expect("a complete sql run") else {
        panic!("asked for sql");
    };
    let mut out = Vec::new();
    let error = tcgcsv_archive::sql(&args, &mut out).expect_err("a path that carries no ids");
    assert!(error.contains("2024-02-08/three"), "{error}");
    assert!(error.contains("not an integer"), "{error}");
    assert!(out.is_empty());
}

#[test]
fn inspect_lists_the_days_it_found_and_the_days_it_did_not() {
    let root = Gone::new("import-inspect");
    let report = root.path().join("report.json");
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
    let Command::Inspect(args) = parse(vec![
        "inspect".to_string(),
        "--unpacked".to_string(),
        root.path().display().to_string(),
        "--work".to_string(),
        root.work().display().to_string(),
        "--report".to_string(),
        report.display().to_string(),
        "--from".to_string(),
        "2024-02-08".to_string(),
        "--to".to_string(),
        "2024-02-10".to_string(),
    ])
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
    fs::write(
        root.path().join("prices-2024-02-08.ppmd.7z"),
        b"not a 7z file at all",
    )
    .expect("a stand-in archive");
    let report = root.path().join("report.json");
    let Command::Inspect(args) = parse(vec![
        "inspect".to_string(),
        "--archives".to_string(),
        root.path().display().to_string(),
        "--work".to_string(),
        root.work().display().to_string(),
        "--report".to_string(),
        report.display().to_string(),
        "--seven-zip".to_string(),
        "/nonexistent/7z".to_string(),
    ])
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
    let script = sql_of(root.path(), "2024-02", &[]);
    assert!(script.contains("COMMIT;"), "{script}");
    let left = fs::read_dir(root.work())
        .expect("the work dir the run was given")
        .count();
    assert_eq!(left, 0, "the run left its own folder and rows behind");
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
    ] {
        let error = parse(argv).expect_err("an incomplete command line");
        assert!(error.contains("usage:"), "{error}");
    }
}
