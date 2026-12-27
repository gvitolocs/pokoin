//! The two runs: `inspect`, which reads the input and says what it holds, and `sql`,
//! which reads a whole month, checks it, spools its rows and only then writes.
//!
//! `sql` writes its first byte after the last row has been read, so a month that is
//! refused anywhere leaves no script behind. What it does write is one transaction: a
//! script that stops halfway is a script that commits nothing.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use crate::archive::{self, Signed};
use crate::args::{read_skip_days, Inspect, Sql};
use crate::copy;
use crate::dates::{self, Day};
use crate::report::{self, DayReport, Summary};
use crate::sql::{File, Part, Plan};
use crate::tree::{self, Source, Tally};
use crate::work::Work;

/// The input's days, each with the archive or the tree that holds it, in date order.
type Found = BTreeMap<Day, Source>;

/// One day read: unpacked when it has to be, its tree walked, its rows handed to
/// `emit` in the order the script writes them.
///
/// An unpacked tree leaves with this call, also when the walk failed: the archive
/// still holds those bytes.
fn through(
    source: &Source,
    day: Day,
    work: &Work,
    program: &Path,
    emit: &mut dyn FnMut(&crate::tree::Row) -> Result<(), String>,
) -> Result<Tally, String> {
    let locator = source.locator(day);
    match source {
        Source::Unpacked { dir } => tree::read_day(dir, day, &locator, emit),
        Source::Archive { path, .. } => {
            let scratch = archive::unpack(program, path, work, day)?;
            let folder = archive::day_folder(&scratch, day, path)?;
            tree::read_day(&folder, day, &locator, emit)
        }
    }
}

/// The day's archive hashed, which only `--archives` has. An archive that cannot be
/// read is a day the run cannot answer for, and the hash's own error names it.
fn hashed(source: &Source) -> Result<Option<String>, String> {
    match source.archive_path() {
        Some(path) => archive::sha256_of(path).map(Some),
        None => Ok(None),
    }
}

/// The span `inspect` walks: the one it was given, or the input's own first and last
/// day.
fn span(args: &Inspect, found: &Found) -> Result<(Day, Day), String> {
    let first = args.from.or_else(|| found.keys().next().copied());
    let last = args.to.or_else(|| found.keys().next_back().copied());
    match (first, last) {
        (Some(first), Some(last)) if last >= first => Ok((first, last)),
        (Some(first), Some(last)) => Err(format!(
            "the span ends {} before it starts {}",
            last.iso(),
            first.iso()
        )),
        _ => Err(format!(
            "{} holds no day to inspect",
            args.input.dir().display()
        )),
    }
}

/// One day of the input, as far as it got: its counts, or the reason it has none.
fn listed(args: &Inspect, source: &Source, day: Day, work: &Work) -> DayReport {
    let name = source.name(day);
    let size_bytes = source.size_bytes();
    let sha256 = match hashed(source) {
        Ok(sha256) => sha256,
        Err(error) => return DayReport::failed(day, name, error),
    };
    match through(source, day, work, &args.seven_zip, &mut |_| Ok(())) {
        Ok(tally) => DayReport::read(day, name, size_bytes, sha256, tally),
        Err(error) => DayReport::failed(day, name, error),
    }
}

pub fn inspect(args: &Inspect) -> Result<Summary, String> {
    let work = Work::open(&args.work)?;
    let found = tree::sources(&args.input)?;
    let (first, last) = span(args, &found)?;
    let days = first.span(last);
    let mut reports = Vec::with_capacity(days.len());
    let mut summary = Summary::default();
    for day in days {
        let one = match found.get(&day) {
            None => DayReport::missing(day),
            Some(source) => listed(args, source, day, &work),
        };
        match &one.tally {
            Some(tally) => {
                summary.prices_files += tally.prices_files;
                summary.rows += tally.rows;
                summary.groups += tally.groups;
                summary.present += 1;
            }
            None if one.missing => summary.missing += 1,
            None => {
                summary.failed += 1;
                eprintln!(
                    "{}: {}",
                    day.iso(),
                    one.error.as_deref().unwrap_or("refused")
                );
            }
        }
        reports.push(one);
    }
    let document = report::document(&args.input.shown(), first, last, &reports);
    report::write(&args.report, &document)?;
    summary.days = reports.len();
    summary.report = Some(args.report.clone());
    Ok(summary)
}

/// The month, read into the spool file: its rows, its day list and its signature.
///
/// Nothing of the script is written from here, because a month is only worth a script
/// once every one of its days has been read.
fn spooled(
    args: &Sql,
    work: &Work,
    spool: &mut crate::work::Spool,
    skipped: &[Day],
    summary: &mut Summary,
) -> Result<(Vec<File>, String), String> {
    let found = tree::month_sources(&args.input, args.month)?;
    if found.is_empty() {
        return Err(format!(
            "{} holds no day of {}",
            args.input.shown(),
            args.month.iso()
        ));
    }
    let mut files = Vec::new();
    let mut signed = Vec::new();
    for (day, source) in &found {
        let name = source.name(*day);
        let sha256 = hashed(source).map_err(|error| format!("{name}: {error}"))?;
        signed.push(Signed {
            name: name.clone(),
            sha256: sha256.clone(),
        });
        summary.days += 1;
        if skipped.contains(day) {
            summary.skipped.push(*day);
            eprintln!("{name}: skipped by --skip-days");
            continue;
        }
        let tally = through(source, *day, work, &args.seven_zip, &mut |row| {
            spool.line(&copy::row_line(row))
        })
        .map_err(|error| format!("{name}: {error}"))?;
        summary.prices_files += tally.prices_files;
        summary.rows += tally.rows;
        summary.groups += tally.groups;
        summary.present += 1;
        eprintln!("{name}: {} rows", tally.rows);
        files.push(File {
            day: *day,
            name,
            sha256,
        });
    }
    Ok((files, archive::signature(&signed)))
}

pub fn sql(args: &Sql, out: &mut impl Write) -> Result<Summary, String> {
    let started_at = dates::started_at();
    let work = Work::open(&args.work)?;
    let skipped = match &args.skip_days {
        Some(file) => read_skip_days(file)?,
        None => Vec::new(),
    };
    let mut summary = Summary::default();
    let mut spool = work.spool()?;
    let (files, signature) = spooled(args, &work, &mut spool, &skipped, &mut summary)?;
    if files.is_empty() {
        return Err(format!(
            "every day of {} is skipped, so there is nothing to import",
            args.month.iso()
        ));
    }
    spool.flush()?;
    let plan = Plan {
        month: args.month,
        source: args.source.clone(),
        started_at,
        signature,
        files,
        skipped: summary.skipped.clone(),
    };
    for part in plan.parts() {
        match part {
            Part::Sql(text) => out
                .write_all(text.as_bytes())
                .map_err(|error| format!("cannot write the import script: {error}"))?,
            Part::Rows => copy::write_script_body(spool.path(), out)?,
        }
    }
    out.flush()
        .map_err(|error| format!("cannot write the import script: {error}"))?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Input;
    use crate::dates::parse_day;
    use std::path::PathBuf;

    struct Gone(PathBuf);

    impl Gone {
        fn new(tag: &str) -> Gone {
            let dir = std::env::temp_dir().join(format!(
                "pokoin-tcgcsv-archive-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since| since.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).expect("a temp folder the test can write");
            Gone(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// One day of a tree: `prices` files holding the given `results` elements,
        /// written exactly as the test wrote them.
        fn day(&self, day: &str, groups: &[(&str, &str, &[&str])]) {
            for (category, group, elements) in groups {
                let dir = self.path().join(day).join(category).join(group);
                std::fs::create_dir_all(&dir).expect("a group folder");
                let body = format!(
                    r#"{{"success": true, "errors": [], "results": [{}]}}"#,
                    elements.join(", ")
                );
                std::fs::write(dir.join("prices"), body).expect("a prices file");
            }
        }
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One row of a `prices` file, as the file writes it.
    fn one(id: i64) -> String {
        format!(r#"{{"productId": {id}, "subTypeName": "X"}}"#)
    }

    fn unpacked(dir: &Path) -> Input {
        Input::Unpacked(dir.to_path_buf())
    }

    fn sql_args(root: &Path, month: &str, skip: Option<&Path>) -> Sql {
        Sql {
            input: unpacked(root),
            work: root.join("work"),
            seven_zip: PathBuf::from(crate::args::DEFAULT_PROGRAM),
            month: crate::dates::parse_month(month).expect("a month of the test's own"),
            skip_days: skip.map(PathBuf::from),
            source: crate::args::DEFAULT_SOURCE.to_string(),
        }
    }

    fn inspect_args(root: &Path, from: Option<&str>, to: Option<&str>) -> Inspect {
        Inspect {
            input: unpacked(root),
            work: root.join("work"),
            seven_zip: PathBuf::from(crate::args::DEFAULT_PROGRAM),
            report: root.join("report.json"),
            from: from.map(parse_day).transpose().expect("a day"),
            to: to.map(parse_day).transpose().expect("a day"),
        }
    }

    fn report_of(args: &Inspect) -> serde_json::Value {
        let text = std::fs::read_to_string(&args.report).expect("the report the run wrote");
        serde_json::from_str(&text).expect("valid JSON")
    }

    #[test]
    fn the_month_is_spooled_before_a_byte_of_the_script_is_written() {
        let root = Gone::new("run-sql");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day(
            "2024-02-09",
            &[("85", "7", &[one(2).as_str(), one(3).as_str()])],
        );
        let args = sql_args(root.path(), "2024-02", None);
        let mut out = Vec::new();
        let summary = sql(&args, &mut out).expect("a script");
        let text = String::from_utf8(out).expect("utf-8");
        assert_eq!(
            (summary.days, summary.present, summary.rows, summary.groups),
            (2, 2, 3, 2)
        );
        assert!(text.starts_with("BEGIN;\n"), "{text}");
        assert!(
            text.ends_with("ANALYZE historical_prices_2024_02;\n"),
            "{text}"
        );
        let body = text
            .find("COPY tcgcsv_archive_rows")
            .expect("the copy statement");
        let first = text
            .find("2024-02-08\t3\t100\t1\tX")
            .expect("the first day");
        let second = text
            .find("2024-02-09\t85\t7\t2\tX")
            .expect("the second day");
        let third = text.find("2024-02-09\t85\t7\t3\tX").expect("the third row");
        assert!(body < first, "the rows came before the COPY");
        assert!(
            first < second && second < third,
            "the rows are out of order"
        );
        assert!(text.contains("\n\\.\n"), "the body does not end");
    }

    #[test]
    fn a_day_that_refuses_the_month_leaves_no_script_behind() {
        let root = Gone::new("run-refused");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-09", &[("3", "100", &["3"])]);
        let args = sql_args(root.path(), "2024-02", None);
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a file that holds no row");
        assert!(error.contains("2024-02-09/3/100/prices"), "{error}");
        assert!(error.contains("is not an object"), "{error}");
        assert!(out.is_empty(), "a script was written after all: {out:?}");
    }

    #[test]
    fn a_skipped_day_is_neither_read_nor_recorded_as_covering_a_category() {
        let root = Gone::new("run-skipped");
        let skipped = root.path().join("skip.txt");
        std::fs::write(&skipped, "2024-02-08\n").expect("a skip file");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-09", &[("3", "101", &[one(2).as_str()])]);
        let args = sql_args(root.path(), "2024-02", Some(&skipped));
        let mut out = Vec::new();
        let summary = sql(&args, &mut out).expect("a script");
        let text = String::from_utf8(out).expect("utf-8");
        assert_eq!((summary.days, summary.present, summary.rows), (2, 1, 1));
        assert_eq!(
            summary.skipped,
            vec![parse_day("2024-02-08").expect("a day")]
        );
        assert!(!text.contains("2024-02-08\t3\t100"), "{text}");
        assert!(
            text.contains("('2024-02-09', '2024-02-09', NULL)"),
            "{text}"
        );
        assert!(text.contains("('2024-02-08')"), "{text}");
        assert!(
            !text.contains("('2024-02-09')"),
            "a day that was imported is listed as skipped"
        );
    }

    #[test]
    fn a_month_with_nothing_to_import_is_refused_before_anything_is_written() {
        let root = Gone::new("run-empty");
        let skipped = root.path().join("skip.txt");
        std::fs::write(&skipped, "2024-02-08\n").expect("a skip file");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        let args = sql_args(root.path(), "2024-02", Some(&skipped));
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("nothing left to import");
        assert!(error.contains("nothing to import"), "{error}");
        assert!(out.is_empty());
        let empty = sql_args(root.path(), "2024-05", None);
        let error = sql(&empty, &mut out).expect_err("a month the input does not have");
        assert!(error.contains("holds no day of 2024-05"), "{error}");
    }

    #[test]
    fn inspect_counts_what_is_there_and_lists_what_is_not() {
        let root = Gone::new("run-inspect");
        root.day(
            "2024-02-08",
            &[
                ("3", "100", &[one(1).as_str()]),
                ("3", "101", &[one(2).as_str(), one(3).as_str()]),
                ("85", "4", &[one(4).as_str()]),
            ],
        );
        let args = inspect_args(root.path(), Some("2024-02-08"), Some("2024-02-10"));
        let summary = inspect(&args).expect("a report");
        assert_eq!(
            (
                summary.days,
                summary.present,
                summary.missing,
                summary.failed,
                summary.rows,
                summary.prices_files
            ),
            (3, 1, 2, 0, 4, 3)
        );
        let read = report_of(&args);
        assert_eq!(read["from"], "2024-02-08");
        assert_eq!(read["to"], "2024-02-10");
        assert_eq!(read["days"][0]["rows"]["3"], 3);
        assert_eq!(read["days"][0]["rows"]["85"], 1);
        assert_eq!(read["days"][0]["groups"]["3"], 2);
        assert_eq!(read["days"][0]["sha256"], serde_json::Value::Null);
        assert_eq!(read["days"][1]["missing"], true);
        assert_eq!(read["days"][2]["missing"], true);
        assert_eq!(read["totals"]["rows"], 4);
        assert_eq!(read["totals"]["missing"], 2);
    }

    #[test]
    fn a_refused_day_is_listed_with_its_error_and_the_run_goes_on() {
        let root = Gone::new("run-inspect-failed");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-09", &[("3", "100", &["3"])]);
        let args = inspect_args(root.path(), None, None);
        let summary = inspect(&args).expect("a report of a day that was refused");
        assert_eq!(
            (
                summary.days,
                summary.present,
                summary.missing,
                summary.failed
            ),
            (2, 1, 0, 1)
        );
        let read = report_of(&args);
        assert_eq!(read["days"][0]["file"], "2024-02-08");
        assert_eq!(read["days"][1]["file"], "2024-02-09");
        let error = read["days"][1]["error"].as_str().expect("an error");
        assert!(error.contains("is not an object"), "{error}");
        assert_eq!(read["totals"]["rows"], 1);
        assert_eq!(read["totals"]["failed"], 1);
    }

    #[test]
    fn an_input_of_no_days_at_all_says_so() {
        let root = Gone::new("run-nothing");
        let args = inspect_args(root.path(), None, None);
        let error = inspect(&args).expect_err("nothing to inspect");
        assert!(error.contains("holds no day to inspect"), "{error}");
    }

    #[test]
    fn a_program_that_is_not_there_is_the_end_of_the_month() {
        let root = Gone::new("run-no-program");
        std::fs::write(
            root.path().join(crate::tree::archive_name(
                parse_day("2024-02-08").expect("a day"),
            )),
            b"not a 7z file at all",
        )
        .expect("a stand-in archive");
        let args = Sql {
            input: crate::args::Input::Archives(root.path().to_path_buf()),
            seven_zip: PathBuf::from("/nonexistent/7z"),
            ..sql_args(root.path(), "2024-02", None)
        };
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a program that does not exist");
        assert!(
            error.contains("cannot start the external program"),
            "{error}"
        );
        assert!(error.contains("/nonexistent/7z"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
        assert!(out.is_empty());
    }
}
